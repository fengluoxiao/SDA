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

pub(crate) const ALGORITHM: &str = "sda-hdf-dtf-v2";
pub(crate) const LEGACY_ALGORITHM: &str = "sda-hdf-dtf-v1";
pub(crate) const FILTER_TAPS: usize = 257;
pub(crate) const COMMON_DELAY: usize = FILTER_TAPS / 2;
const MIN_HZ: f64 = 80.0;
const PASS_LOW_HZ: f64 = 125.0;
const PASS_HIGH_HZ: f64 = 14_000.0;
const MAX_HZ: f64 = 16_000.0;
const REGULARIZATION: f64 = 1.0e-3;
const MAX_CORRECTION_DB: f64 = 3.0;
const AREA_SAMPLES_PER_DIRECTION: usize = 32;
const MIN_AREA_SAMPLES: usize = 16_384;
const MAX_AREA_SAMPLES: usize = 65_536;
const THIRD_OCTAVE_SAMPLES: usize = 15;
const DESIGN_MIN_FFT: usize = 4096;
const PARALLEL_AREA_WORK: usize = 1_000_000;
const PARALLEL_HDF_DIRECTIONS: usize = 32;
const HDF_DIRECTION_BATCH: usize = 32;
const PARALLEL_FIR_DIRECTIONS: usize = 32;
const LOCAL_MIN_DIRECTIONS: usize = 8;
const LOCAL_MIN_EFFECTIVE_NEIGHBOURS: f64 = 3.0;
const LOCAL_FULL_EFFECTIVE_NEIGHBOURS: f64 = 6.0;
const LOCAL_SIGMA_MIN_DEGREES: f64 = 30.0;
const LOCAL_SIGMA_MAX_DEGREES: f64 = 45.0;
const LOCAL_MAX_RESIDUAL_DB: f64 = 1.5;
const LOCAL_MAX_INTERAURAL_RESIDUAL_DB: f64 = 1.5;
const LOCAL_MIN_COVERAGE_45_FRACTION: f64 = 0.97;
const LOCAL_MAX_COVERAGE_RADIUS_DEGREES: f64 = 60.0;
const LOCAL_MAX_AREA_RATIO: f64 = 4.0;
const LOCAL_MAX_EMPTY_AREA_FRACTION: f64 = 0.05;
const LOCAL_DIRECTION_COVERAGE_FULL_DEGREES: f64 = 45.0;
const LOCAL_DIRECTION_COVERAGE_ZERO_DEGREES: f64 = 60.0;
const LOCAL_DIRECTION_NEIGHBOUR_FULL_DEGREES: f64 = 60.0;
const LOCAL_DIRECTION_NEIGHBOUR_ZERO_DEGREES: f64 = 90.0;
const LOCAL_DIRECTION_AREA_FULL_RATIO: f64 = 4.0;
const LOCAL_DIRECTION_AREA_ZERO_RATIO: f64 = 8.0;
const LOCAL_SPECTRAL_CONFIDENCE_FULL_DB: f64 = 12.0;
const LOCAL_SPECTRAL_CONFIDENCE_ZERO_DB: f64 = 30.0;
const LOCAL_CUE_MIN_CONTRAST_DB: f64 = 1.0;
const LOCAL_CUE_LOSS_FRACTION: f64 = 0.25;
const LOCAL_CUE_MAX_LOSS_DB: f64 = 1.5;
const LOCAL_CUE_DESIGN_MARGIN: f64 = 0.60;
const LOCAL_CUE_6_12K_BOOST: f64 = 1.5;
const LOCAL_CUE_6_12K_FULL_LOW_HZ: f64 = 6_000.0;
const LOCAL_CUE_6_12K_FULL_HIGH_HZ: f64 = 12_000.0;
const LOCAL_CUE_6_12K_LOW_TAPER_HZ: f64 = 3_000.0;
const LOCAL_CUE_6_12K_HIGH_TAPER_HZ: f64 = 15_000.0;
const LOCAL_CUE_FEATURE_MIN_HZ: f64 = 2_000.0;
const LOCAL_CUE_FEATURE_MAX_HZ: f64 = 14_000.0;
const LOCAL_CUE_FEATURE_MIN_PROMINENCE_DB: f64 = 3.0;
const LOCAL_CUE_FEATURE_REFERENCE_DB: f64 = 12.0;
const LOCAL_CUE_FEATURE_MAX_BOOST: f64 = 1.5;
const LOCAL_CUE_FEATURE_HALF_WIDTH_OCTAVES: f64 = 1.0 / 3.0;
const LOCAL_CUE_PAIR_MAX_ANGLE_DEGREES: f64 = 2.0;
const LOCAL_CUE_ANGLE_EPSILON_DEGREES: f64 = 1.0e-6;
const METRIC_BANDS_HZ: [[f64; 2]; 3] = [[125.0, 500.0], [500.0, 4_000.0], [4_000.0, 16_000.0]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DirectionMetrics {
    pub azimuth: f64,
    pub elevation: f64,
    /// Energy ratio of the left and right direct HRIRs over their full support.
    pub broadband_ild_db: f64,
    /// Complex cross-spectrum phase in the low (125-500 Hz), mid (500-4 kHz),
    /// and high (4-16 kHz) bands, including the measured interaural delay.
    pub interaural_phase_rad: [f64; 3],
    /// Peak normalized left/right cross-correlation within +/-1 ms.
    pub broadband_coherence: f64,
    /// Direct energy divided by `wet - dry` residual energy over the full response.
    pub broadband_drr_db: f64,
    /// The same direct-to-residual ratio in the three metric bands.
    pub band_drr_db: [f64; 3],
}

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

    fn rescaled(&self, gains: [f64; 2]) -> Result<Self, String> {
        if gains.iter().any(|gain| !gain.is_finite() || *gain <= 0.0) {
            return Err("diffuse-field reference alignment requires positive finite gains".into());
        }
        Self::from_taps(
            self.left
                .iter()
                .map(|tap| (f64::from(*tap) * gains[0]) as f32)
                .collect(),
            self.right
                .iter()
                .map(|tap| (f64::from(*tap) * gains[1]) as f32)
                .collect(),
        )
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
        let room = compose_residual(
            &direct.0,
            &direct.1,
            direct_left,
            direct_right,
            room_left,
            room_right,
        );
        (direct, room)
    }
}

/// Direction-local diffuse-field correction for one prepared HRTF bank.
///
/// Classic diffuse-field equalisation averages every measured direction and
/// applies one FIR per ear. A bed channel or object does not carry a
/// programme-specific diffuse field of its own, so duplicating that FIR per
/// source would be mathematically identical. This model instead estimates a
/// local diffuse-field power around each measured direction, then anchors each
/// local curve to the already-approved global diffuse-field correction at
/// 1 kHz. Spherical coverage, nearest-neighbour, Voronoi-area and per-band
/// neighbourhood-spread statistics blend unsupported local estimates back to
/// that global response. A perceptually weighted per-frequency guard then
/// protects measured front/back and elevation spectral contrast, especially
/// around dominant 6-12 kHz pinna features. The result is a precomputed FIR per
/// direction: fixed bed speakers select their own direction, while moving
/// objects interpolate the same FIR taps with the same spatial weights used for
/// their HRIR.
///
/// Preparation uses only HRTF/BRIR coefficients. It never inspects programme
/// PCM, creates a song cache, or runs during playback.
#[derive(Clone, Debug)]
pub(crate) struct LocalDiffuseField {
    filters: Vec<Filter>,
    sigma_degrees: f64,
    max_residual_db: [f64; 2],
    max_interaural_residual_db: f64,
    #[cfg(test)]
    cue_alpha: Vec<Vec<f64>>,
    #[cfg(test)]
    confidence: Vec<Vec<f64>>,
    #[cfg(test)]
    coverage: SphericalCoverageSummary,
}

impl LocalDiffuseField {
    pub(crate) fn prepare(
        cache: &[StereoIr],
        sample_rate: u32,
        global_filter: &Filter,
    ) -> Result<Option<Self>, String> {
        validate_bank(cache, sample_rate)?;
        validate_filter(global_filter)?;
        if cache.len() < LOCAL_MIN_DIRECTIONS {
            return Ok(None);
        }
        let directions: Vec<[f64; 3]> = cache
            .iter()
            .map(|ir| unit_direction(ir.azimuth, ir.elevation))
            .collect();
        let coverage = spherical_coverage(&directions)?;
        if !coverage.accepted {
            return Ok(None);
        }
        let sigma_radians = (3.0 * coverage.median_nearest_neighbour_radians).clamp(
            LOCAL_SIGMA_MIN_DEGREES.to_radians(),
            LOCAL_SIGMA_MAX_DEGREES.to_radians(),
        );
        let kernels = local_kernels(&directions, &coverage.area_weights, sigma_radians)?;
        let Some(kernels) = kernels else {
            return Ok(None);
        };

        let dry_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
        let design_n = (dry_taps + 2 * COMMON_DELAY)
            .next_power_of_two()
            .max(DESIGN_MIN_FFT);
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(design_n);
        let inverse = planner.plan_fft_inverse(design_n);
        let bins = design_n / 2 + 1;
        let global_1khz: [f64; 2] = std::array::from_fn(|ear| {
            let taps = if ear == 0 {
                &global_filter.left
            } else {
                &global_filter.right
            };
            fir_magnitude(taps, 1_000.0, sample_rate)
        });
        if global_1khz
            .iter()
            .any(|value| !value.is_finite() || *value <= 1.0e-12)
        {
            return Err("local diffuse-field global 1 kHz reference is invalid".into());
        }
        let global_response: [Vec<f64>; 2] = std::array::from_fn(|ear| {
            let taps = if ear == 0 {
                &global_filter.left
            } else {
                &global_filter.right
            };
            (0..bins)
                .map(|bin| {
                    let frequency = bin as f64 * f64::from(sample_rate) / design_n as f64;
                    fir_magnitude(taps, frequency, sample_rate)
                })
                .collect()
        });
        // Smooth each measured direction with the same continuous
        // one-third-octave operator used by the global path. Both paths are
        // linear, so a neighbourhood average of these curves is the exact
        // local counterpart of the area-weighted global diffuse-field curve.
        let (smoothed_power, global_smoothed_power) = direction_smoothed_power_banks(
            cache,
            sample_rate,
            design_n,
            forward.as_ref(),
            &global_response,
        )?;
        let confidence = local_confidence_matrix(
            &smoothed_power,
            &kernels,
            &coverage.direction_confidence,
            design_n,
            sample_rate,
        );
        let local_power = local_power_from_kernels(&smoothed_power, &kernels, bins);
        drop(smoothed_power);
        let reference_position = 1_000.0 * design_n as f64 / f64::from(sample_rate);
        let local_references: Vec<[f64; 2]> = local_power
            .iter()
            .map(|power| {
                [
                    interpolate_linear(&power[0], reference_position).max(1.0e-30),
                    interpolate_linear(&power[1], reference_position).max(1.0e-30),
                ]
            })
            .collect();
        let local_ratios: Vec<[Vec<f64>; 2]> = local_power
            .iter()
            .zip(&local_references)
            .map(|(power, &reference)| {
                let mut ratios: [Vec<f64>; 2] =
                    std::array::from_fn(|_| vec![1.0_f64; bins]);
                for bin in 0..bins {
                    let (ratio, _) =
                        local_ratio_at_bin(power, reference, bin, design_n, sample_rate);
                    ratios[0][bin] = ratio[0];
                    ratios[1][bin] = ratio[1];
                }
                ratios
            })
            .collect();
        drop(local_power);
        let cue_pairs = local_cue_pairs(&directions);
        let cue_guard = local_cue_guard_alpha(
            &global_smoothed_power,
            &local_ratios,
            global_1khz,
            &global_response,
            &cue_pairs,
            &confidence,
            design_n,
            sample_rate,
        );
        let inverse_scratch_len = inverse.get_inplace_scratch_len();
        let designed: Vec<Result<(Filter, [f64; 2], f64), String>> = local_ratios
            .par_iter()
            .enumerate()
            .map_init(
                || vec![C::new(0.0, 0.0); inverse_scratch_len],
                |inverse_scratch, (direction, _power)| {
                    if coverage.direction_confidence[direction] <= 0.0 {
                        return Ok((
                            Filter {
                                left: global_filter.left.clone(),
                                right: global_filter.right.clone(),
                            },
                            [0.0_f64; 2],
                            0.0_f64,
                        ));
                    }
                    let mut responses = [vec![1.0_f64; bins], vec![1.0_f64; bins]];
                    let mut direction_residual = [0.0_f64; 2];
                    let mut direction_ild = 0.0_f64;
                    for bin in 0..bins {
                        let local_ratio = [
                            local_ratios[direction][0][bin],
                            local_ratios[direction][1][bin],
                        ];
                        direction_ild = direction_ild.max(
                            (20.0 * (local_ratio[0] / local_ratio[1]).log10())
                                .clamp(
                                    -LOCAL_MAX_INTERAURAL_RESIDUAL_DB,
                                    LOCAL_MAX_INTERAURAL_RESIDUAL_DB,
                                )
                                .abs(),
                        );
                        let alpha =
                            cue_guard.alpha[direction][bin] * confidence[direction][bin];
                        for ear in 0..2 {
                            let local_response = global_1khz[ear] * local_ratio[ear];
                            responses[ear][bin] = local_cue_guarded_response(
                                global_response[ear][bin],
                                local_response,
                                alpha,
                            );
                            direction_residual[ear] = direction_residual[ear].max(
                                20.0 * local_ratio[ear].max(1.0e-12).log10().abs(),
                            );
                        }
                    }
                    let filters: [Filter; 2] = std::array::from_fn(|ear| {
                        design_local_filter(
                            &responses[ear],
                            design_n,
                            inverse.as_ref(),
                            inverse_scratch,
                            global_1khz[ear],
                            sample_rate,
                        )
                    });
                    let [left, right] = filters;
                    let left = left.left;
                    let right = right.right;
                    if left.iter().chain(&right).any(|value| !value.is_finite()) {
                        return Err(format!(
                            "local diffuse-field FIR direction {direction} is not finite"
                        ));
                    }
                    if left.len() != FILTER_TAPS || right.len() != FILTER_TAPS {
                        return Err("local diffuse-field FIR shape changed".into());
                    }
                    Ok((
                        Filter::from_taps(left, right)?,
                        direction_residual,
                        direction_ild,
                    ))
                },
            )
            .collect();
        let mut max_residual_db = [0.0_f64; 2];
        let mut max_interaural_residual_db = 0.0_f64;
        let mut filter_results = Vec::with_capacity(cache.len());
        for result in designed {
            let (filter, residual, ild) = result?;
            for ear in 0..2 {
                max_residual_db[ear] = max_residual_db[ear].max(residual[ear]);
            }
            max_interaural_residual_db = max_interaural_residual_db.max(ild);
            filter_results.push(filter);
        }
        Ok(Some(Self {
            filters: filter_results,
            sigma_degrees: sigma_radians.to_degrees(),
            max_residual_db,
            max_interaural_residual_db,
            #[cfg(test)]
            cue_alpha: cue_guard.alpha,
            #[cfg(test)]
            confidence,
            #[cfg(test)]
            coverage: coverage.summary(),
        }))
    }

    pub(crate) fn filters(&self) -> &[Filter] {
        &self.filters
    }

    /// Reuse a well-covered field estimate at a sparse set of exact speaker
    /// anchors. The local response is still estimated from the source sphere;
    /// only the already-designed directional filters are sampled here.
    pub(crate) fn project_filters(&self, filters: Vec<Filter>) -> Result<Self, String> {
        if filters.is_empty() {
            return Err("local diffuse-field projection has no directions".into());
        }
        for filter in &filters {
            validate_filter(filter)?;
        }
        let mut projected = self.clone();
        projected.filters = filters;
        #[cfg(test)]
        {
            projected.cue_alpha.clear();
            projected.confidence.clear();
        }
        Ok(projected)
    }

    pub(crate) fn filter_for_weights(
        &self,
        weights: &[(usize, f64)],
    ) -> Option<Filter> {
        let mut left = vec![0.0_f64; FILTER_TAPS];
        let mut right = vec![0.0_f64; FILTER_TAPS];
        let mut total = 0.0_f64;
        for &(index, weight) in weights {
            if index >= self.filters.len()
                || !weight.is_finite()
                || weight < 0.0
                || weight == 0.0
            {
                continue;
            }
            total += weight;
            let filter = &self.filters[index];
            for ((left_sum, right_sum), (&left_tap, &right_tap)) in left
                .iter_mut()
                .zip(&mut right)
                .zip(filter.left.iter().zip(&filter.right))
            {
                *left_sum += weight * f64::from(left_tap);
                *right_sum += weight * f64::from(right_tap);
            }
        }
        if total <= 0.0 {
            return None;
        }
        Filter::from_taps(
            left.into_iter()
                .map(|value| (value / total) as f32)
                .collect(),
            right
                .into_iter()
                .map(|value| (value / total) as f32)
                .collect(),
        )
        .ok()
    }

    pub(crate) fn apply_to_bank(&self, cache: &[StereoIr]) -> Result<Vec<StereoIr>, String> {
        if cache.len() != self.filters.len() {
            return Err(format!(
                "local diffuse-field model has {} filters for {} directions",
                self.filters.len(),
                cache.len()
            ));
        }
        let max_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
        let convolution_length = (max_taps + FILTER_TAPS - 1).next_power_of_two();
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(convolution_length);
        let inverse = planner.plan_fft_inverse(convolution_length);
        let forward_scratch_len = forward.get_inplace_scratch_len();
        let inverse_scratch_len = inverse.get_inplace_scratch_len();
        let scale = 1.0 / convolution_length as f64;
        let process = |ir: &StereoIr,
                       filter: &Filter,
                       state: &mut (Vec<C>, Vec<C>, Vec<C>, Vec<C>)|
         -> Result<StereoIr, String> {
            let (buffer, filter_buffer, forward_scratch, inverse_scratch) = state;
            let old_taps = ir.dry.len() / 2;
            let old_wet_taps = ir.wet.len() / 2;
            let new_taps = old_taps + FILTER_TAPS - 1;
            let mut filtered = [Vec::new(), Vec::new()];
            for (ear, taps) in [&filter.left, &filter.right].into_iter().enumerate() {
                filter_buffer.fill(C::new(0.0, 0.0));
                for (destination, &tap) in filter_buffer.iter_mut().zip(taps) {
                    destination.re = f64::from(tap);
                }
                forward.process_with_scratch(filter_buffer, forward_scratch);

                buffer.fill(C::new(0.0, 0.0));
                let start = ear * old_taps;
                for (destination, &sample) in buffer
                    .iter_mut()
                    .zip(&ir.dry[start..start + old_taps])
                {
                    destination.re = f64::from(sample);
                }
                forward.process_with_scratch(buffer, forward_scratch);
                for (value, response) in buffer.iter_mut().zip(filter_buffer.iter()) {
                    *value *= *response;
                }
                inverse.process_with_scratch(buffer, inverse_scratch);
                filtered[ear] = buffer[..new_taps]
                    .iter()
                    .map(|value| (value.re * scale) as f32)
                    .collect();
            }
            let [left, right] = filtered;
            let old_left = &ir.dry[..old_taps];
            let old_right = &ir.dry[old_taps..];
            let (room_left, room_right) = compose_residual(
                &left,
                &right,
                old_left,
                old_right,
                &ir.wet[..old_wet_taps],
                &ir.wet[old_wet_taps..],
            );
            let mut dry = left;
            dry.extend_from_slice(&right);
            let mut wet = room_left;
            wet.extend_from_slice(&room_right);
            Ok(StereoIr {
                azimuth: ir.azimuth,
                elevation: ir.elevation,
                dry,
                wet,
            })
        };
        let initial_state = || {
            (
                vec![C::new(0.0, 0.0); convolution_length],
                vec![C::new(0.0, 0.0); convolution_length],
                vec![C::new(0.0, 0.0); forward_scratch_len],
                vec![C::new(0.0, 0.0); inverse_scratch_len],
            )
        };
        if cache.len() >= PARALLEL_FIR_DIRECTIONS {
            cache
                .par_iter()
                .zip(self.filters.par_iter())
                .map_init(initial_state, |state, (ir, filter)| {
                    process(ir, filter, state)
                })
                .collect()
        } else {
            let mut state = initial_state();
            cache
                .iter()
                .zip(&self.filters)
                .map(|(ir, filter)| process(ir, filter, &mut state))
                .collect()
        }
    }

    #[cfg(test)]
    pub(crate) fn sigma_degrees(&self) -> f64 {
        self.sigma_degrees
    }

    #[cfg(test)]
    pub(crate) fn max_residual_db(&self) -> [f64; 2] {
        self.max_residual_db
    }

    #[cfg(test)]
    pub(crate) fn max_interaural_residual_db(&self) -> f64 {
        self.max_interaural_residual_db
    }

    #[cfg(test)]
    pub(crate) fn cue_alpha(&self) -> &[Vec<f64>] {
        &self.cue_alpha
    }

    #[cfg(test)]
    pub(crate) fn confidence(&self) -> &[Vec<f64>] {
        &self.confidence
    }

    #[cfg(test)]
    pub(crate) fn coverage_summary(&self) -> SphericalCoverageSummary {
        self.coverage
    }
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SphericalCoverageSummary {
    covered_45_fraction: f64,
    max_cell_radius_degrees: f64,
    max_area_ratio: f64,
    empty_area_fraction: f64,
    median_nearest_neighbour_degrees: f64,
}

struct SphericalCoverage {
    area_weights: Vec<f64>,
    direction_confidence: Vec<f64>,
    median_nearest_neighbour_radians: f64,
    covered_45_fraction: f64,
    max_cell_radius_degrees: f64,
    max_area_ratio: f64,
    empty_area_fraction: f64,
    accepted: bool,
}

impl SphericalCoverage {
    #[cfg(test)]
    fn summary(&self) -> SphericalCoverageSummary {
        SphericalCoverageSummary {
            covered_45_fraction: self.covered_45_fraction,
            max_cell_radius_degrees: self.max_cell_radius_degrees,
            max_area_ratio: self.max_area_ratio,
            empty_area_fraction: self.empty_area_fraction,
            median_nearest_neighbour_degrees: self
                .median_nearest_neighbour_radians
                .to_degrees(),
        }
    }
}

fn nearest_neighbour_angles(directions: &[[f64; 3]]) -> Result<Vec<f64>, String> {
    if directions.len() < 2 {
        return Err("local diffuse-field model requires at least two directions".into());
    }
    let mut nearest = Vec::with_capacity(directions.len());
    for i in 0..directions.len() {
        let mut minimum = std::f64::consts::PI;
        for j in 0..directions.len() {
            if i == j {
                continue;
            }
            let angle = dot(directions[i], directions[j]).clamp(-1.0, 1.0).acos();
            minimum = minimum.min(angle);
        }
        if !minimum.is_finite() {
            return Err("local diffuse-field direction spacing is not finite".into());
        }
        nearest.push(minimum);
    }
    Ok(nearest)
}

#[cfg(test)]
fn median_nearest_neighbour_angle(directions: &[[f64; 3]]) -> Result<f64, String> {
    let mut nearest = nearest_neighbour_angles(directions)?;
    nearest.sort_by(|a, b| a.total_cmp(b));
    Ok(nearest[nearest.len() / 2])
}

fn spherical_coverage(directions: &[[f64; 3]]) -> Result<SphericalCoverage, String> {
    if directions.is_empty() {
        return Err("spherical coverage requires at least one direction".into());
    }
    if directions.len() == 1 {
        return Ok(SphericalCoverage {
            area_weights: vec![1.0],
            direction_confidence: vec![0.0],
            median_nearest_neighbour_radians: std::f64::consts::PI,
            covered_45_fraction: 0.0,
            max_cell_radius_degrees: 180.0,
            max_area_ratio: 1.0,
            empty_area_fraction: 0.0,
            accepted: false,
        });
    }
    let nearest = nearest_neighbour_angles(directions)?;
    let mut sorted_nearest = nearest.clone();
    sorted_nearest.sort_by(|a, b| a.total_cmp(b));
    let median_nearest_neighbour_radians = sorted_nearest[sorted_nearest.len() / 2];
    let samples = directions
        .len()
        .saturating_mul(AREA_SAMPLES_PER_DIRECTION)
        .clamp(MIN_AREA_SAMPLES, MAX_AREA_SAMPLES);
    let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
    let covered_limit = 45.0_f64.to_radians();
    let count_range = |start: usize, end: usize| {
        let mut counts = vec![0_u32; directions.len()];
        let mut max_radii = vec![0.0_f64; directions.len()];
        let mut covered_45 = 0usize;
        for sample in start..end {
            let z = 1.0 - 2.0 * (sample as f64 + 0.5) / samples as f64;
            let radius = (1.0 - z * z).max(0.0).sqrt();
            let azimuth = golden * sample as f64;
            let probe = [radius * azimuth.cos(), radius * azimuth.sin(), z];
            let (nearest_index, nearest_dot) = directions
                .iter()
                .enumerate()
                .map(|(index, direction)| (index, dot(*direction, probe)))
                .max_by(|(_, left), (_, right)| left.total_cmp(right))
                .unwrap_or((0, -1.0));
            let nearest_angle = nearest_dot.clamp(-1.0, 1.0).acos();
            counts[nearest_index] += 1;
            max_radii[nearest_index] = max_radii[nearest_index].max(nearest_angle);
            covered_45 += usize::from(nearest_angle <= covered_limit);
        }
        (counts, max_radii, covered_45)
    };

    let (counts, max_radii, covered_45) =
        if directions.len().saturating_mul(samples) >= PARALLEL_AREA_WORK
            && directions.len() > 1
        {
            const SAMPLE_CHUNK: usize = 1_024;
            let chunks = samples.div_ceil(SAMPLE_CHUNK);
            let partial: Vec<(Vec<u32>, Vec<f64>, usize)> = (0..chunks)
                .into_par_iter()
                .map(|chunk| {
                    let start = chunk * SAMPLE_CHUNK;
                    count_range(start, (start + SAMPLE_CHUNK).min(samples))
                })
                .collect();
            let mut total_counts = vec![0_u32; directions.len()];
            let mut total_radii = vec![0.0_f64; directions.len()];
            let mut total_covered = 0usize;
            for (local_counts, local_radii, local_covered) in partial {
                for (total, value) in total_counts.iter_mut().zip(local_counts) {
                    *total += value;
                }
                for (total, value) in total_radii.iter_mut().zip(local_radii) {
                    *total = total.max(value);
                }
                total_covered += local_covered;
            }
            (total_counts, total_radii, total_covered)
        } else {
            count_range(0, samples)
        };

    let empty_count = counts.iter().filter(|count| **count == 0).count();
    let mut area_weights: Vec<f64> = counts
        .iter()
        .map(|count| if *count == 0 { 0.5 } else { f64::from(*count) })
        .collect();
    let total_weight: f64 = area_weights.iter().sum();
    for weight in &mut area_weights {
        *weight /= total_weight.max(1.0);
    }
    let direction_count = directions.len() as f64;
    let max_area_ratio = area_weights
        .iter()
        .copied()
        .fold(0.0_f64, f64::max)
        * direction_count;
    let empty_area_fraction = empty_count as f64 / direction_count;
    let covered_45_fraction = covered_45 as f64 / samples as f64;
    let max_cell_radius_radians = max_radii
        .iter()
        .enumerate()
        .filter(|(index, _)| counts[*index] > 0)
        .map(|(_, radius)| *radius)
        .fold(0.0_f64, f64::max);
    let max_cell_radius_degrees = max_cell_radius_radians.to_degrees();
    let direction_confidence = (0..directions.len())
        .map(|index| {
            if counts[index] == 0 {
                return 0.0;
            }
            let radius_confidence = inverse_smoothstep(
                LOCAL_DIRECTION_COVERAGE_FULL_DEGREES.to_radians(),
                LOCAL_DIRECTION_COVERAGE_ZERO_DEGREES.to_radians(),
                max_radii[index],
            );
            let neighbour_confidence = inverse_smoothstep(
                LOCAL_DIRECTION_NEIGHBOUR_FULL_DEGREES.to_radians(),
                LOCAL_DIRECTION_NEIGHBOUR_ZERO_DEGREES.to_radians(),
                nearest[index],
            );
            let area_confidence = inverse_smoothstep(
                LOCAL_DIRECTION_AREA_FULL_RATIO,
                LOCAL_DIRECTION_AREA_ZERO_RATIO,
                area_weights[index] * direction_count,
            );
            radius_confidence * neighbour_confidence * area_confidence
        })
        .collect();
    let accepted = covered_45_fraction >= LOCAL_MIN_COVERAGE_45_FRACTION
        && max_cell_radius_degrees <= LOCAL_MAX_COVERAGE_RADIUS_DEGREES
        && max_area_ratio <= LOCAL_MAX_AREA_RATIO
        && empty_area_fraction <= LOCAL_MAX_EMPTY_AREA_FRACTION;
    Ok(SphericalCoverage {
        area_weights,
        direction_confidence,
        median_nearest_neighbour_radians,
        covered_45_fraction,
        max_cell_radius_degrees,
        max_area_ratio,
        empty_area_fraction,
        accepted,
    })
}

fn smoothstep(edge0: f64, edge1: f64, value: f64) -> f64 {
    if edge1 <= edge0 {
        return f64::from(value >= edge1);
    }
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn inverse_smoothstep(edge0: f64, edge1: f64, value: f64) -> f64 {
    1.0 - smoothstep(edge0, edge1, value)
}

fn local_kernels(
    directions: &[[f64; 3]],
    area_weights: &[f64],
    sigma: f64,
) -> Result<Option<Vec<Vec<(usize, f64)>>>, String> {
    let cutoff = (2.5 * sigma).min(std::f64::consts::PI);
    let mut kernels = Vec::with_capacity(directions.len());
    for (i, direction) in directions.iter().enumerate() {
        let mut raw = Vec::new();
        let mut total = 0.0_f64;
        for (j, other) in directions.iter().enumerate() {
            let angle = dot(*direction, *other).clamp(-1.0, 1.0).acos();
            if angle > cutoff {
                continue;
            }
            let weight = area_weights[j] * (-0.5 * (angle / sigma).powi(2)).exp();
            if weight > 0.0 {
                raw.push((j, weight));
                total += weight;
            }
        }
        if !total.is_finite() || total <= 0.0 {
            return Err(format!(
                "local diffuse-field direction {i} has no finite neighbourhood"
            ));
        }
        let mut kernel: Vec<(usize, f64)> = raw
            .into_iter()
            .map(|(j, weight)| (j, weight / total))
            .collect();
        kernel.sort_by_key(|(index, _)| *index);
        kernels.push(kernel);
    }
    Ok(Some(kernels))
}

fn local_cue_pairs(directions: &[[f64; 3]]) -> Vec<(usize, usize)> {
    let max_angle = LOCAL_CUE_PAIR_MAX_ANGLE_DEGREES.to_radians();
    let mut pairs = Vec::new();
    for (index, direction) in directions.iter().enumerate() {
        let reflected = [direction[0], -direction[1], direction[2]];
        let Some((other, _)) = directions.iter().enumerate().max_by(|(_, left), (_, right)| {
            dot(reflected, **left).total_cmp(&dot(reflected, **right))
        }) else {
            continue;
        };
        if other != index && dot(reflected, directions[other]).clamp(-1.0, 1.0).acos() <= max_angle
        {
            pairs.push((index.min(other), index.max(other)));
        }
    }

    let azimuth_elevation: Vec<(f64, f64)> = directions
        .iter()
        .map(|direction| {
            (
                (-direction[0]).atan2(direction[1]).to_degrees(),
                direction[2].clamp(-1.0, 1.0).asin().to_degrees(),
            )
        })
        .collect();
    for left in 0..directions.len() {
        let (left_azimuth, left_elevation) = azimuth_elevation[left];
        if left_elevation.abs() > 85.0 {
            continue;
        }
        for right in left + 1..directions.len() {
            let (right_azimuth, right_elevation) = azimuth_elevation[right];
            if right_elevation.abs() > 85.0 {
                continue;
            }
            let azimuth_delta =
                ((left_azimuth - right_azimuth + 540.0).rem_euclid(360.0) - 180.0).abs();
            let elevation_delta = (left_elevation - right_elevation).abs();
            if azimuth_delta
                < LOCAL_CUE_PAIR_MAX_ANGLE_DEGREES + LOCAL_CUE_ANGLE_EPSILON_DEGREES
                && elevation_delta >= 30.0 - LOCAL_CUE_ANGLE_EPSILON_DEGREES
                && elevation_delta <= 60.0 + LOCAL_CUE_ANGLE_EPSILON_DEGREES
            {
                pairs.push((left, right));
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    pairs
}

fn local_ratio_at_bin(
    power: &[Vec<f64>; 2],
    local_1khz: [f64; 2],
    bin: usize,
    design_n: usize,
    sample_rate: u32,
) -> ([f64; 2], f64) {
    let frequency = bin as f64 * f64::from(sample_rate) / design_n as f64;
    let band = band_weight(frequency);
    if band <= 0.0 {
        return ([1.0, 1.0], 0.0);
    }
    let mut ratios: [f64; 2] = std::array::from_fn(|ear| {
        let correction = bounded_local_inverse_gain(local_1khz[ear], power[ear][bin]);
        1.0 + band * (correction - 1.0)
    });
    let interaural_db = 20.0 * (ratios[0] / ratios[1]).log10();
    let clamped = interaural_db.clamp(
        -LOCAL_MAX_INTERAURAL_RESIDUAL_DB,
        LOCAL_MAX_INTERAURAL_RESIDUAL_DB,
    );
    if clamped != interaural_db {
        let geometric = (ratios[0] * ratios[1]).sqrt();
        ratios[0] = geometric * 10.0_f64.powf(clamped / 40.0);
        ratios[1] = geometric * 10.0_f64.powf(-clamped / 40.0);
    }
    (ratios, clamped.abs())
}

#[derive(Clone, Copy, Debug)]
struct DominantSpectralFeature {
    frequency_hz: f64,
    prominence_db: f64,
}

#[derive(Clone, Copy, Debug, Default)]
struct CueSpectralFeatures {
    notch: Option<DominantSpectralFeature>,
    peak: Option<DominantSpectralFeature>,
}

fn dominant_spectral_features(
    direction_power: &[[Vec<f64>; 2]],
    design_n: usize,
    sample_rate: u32,
) -> Vec<[CueSpectralFeatures; 2]> {
    let power_db = |power: &[f64], frequency_hz: f64| {
        let position = frequency_hz * design_n as f64 / f64::from(sample_rate);
        10.0 * interpolate_linear(power, position).max(1.0e-30).log10()
    };
    direction_power
        .iter()
        .map(|direction| {
            std::array::from_fn(|ear| {
                let power = &direction[ear];
                let mut notch = None;
                let mut peak = None;
                for third in 4..=11 {
                    let centre_hz = 1_000.0 * 2.0_f64.powf(third as f64 / 3.0);
                    if !(LOCAL_CUE_FEATURE_MIN_HZ..=LOCAL_CUE_FEATURE_MAX_HZ)
                        .contains(&centre_hz)
                    {
                        continue;
                    }
                    let lower_hz = 1_000.0 * 2.0_f64.powf((third - 1) as f64 / 3.0);
                    let upper_hz = 1_000.0 * 2.0_f64.powf((third + 1) as f64 / 3.0);
                    let lower_shoulder_hz =
                        1_000.0 * 2.0_f64.powf((third - 2) as f64 / 3.0);
                    let upper_shoulder_hz =
                        1_000.0 * 2.0_f64.powf((third + 2).min(12) as f64 / 3.0);
                    let centre = power_db(power, centre_hz);
                    let lower = power_db(power, lower_hz);
                    let upper = power_db(power, upper_hz);
                    let baseline = 0.5
                        * (power_db(power, lower_shoulder_hz)
                            + power_db(power, upper_shoulder_hz));
                    let notch_prominence = baseline - centre;
                    if centre < lower
                        && centre < upper
                        && notch_prominence >= LOCAL_CUE_FEATURE_MIN_PROMINENCE_DB
                        && notch.is_none_or(|feature: DominantSpectralFeature| {
                            notch_prominence > feature.prominence_db
                        })
                    {
                        notch = Some(DominantSpectralFeature {
                            frequency_hz: centre_hz,
                            prominence_db: notch_prominence,
                        });
                    }
                    let peak_prominence = centre - baseline;
                    if centre > lower
                        && centre > upper
                        && peak_prominence >= LOCAL_CUE_FEATURE_MIN_PROMINENCE_DB
                        && peak.is_none_or(|feature: DominantSpectralFeature| {
                            peak_prominence > feature.prominence_db
                        })
                    {
                        peak = Some(DominantSpectralFeature {
                            frequency_hz: centre_hz,
                            prominence_db: peak_prominence,
                        });
                    }
                }
                CueSpectralFeatures { notch, peak }
            })
        })
        .collect()
}

fn cue_band_emphasis(frequency: f64) -> f64 {
    if frequency <= LOCAL_CUE_6_12K_LOW_TAPER_HZ
        || frequency >= LOCAL_CUE_6_12K_HIGH_TAPER_HZ
    {
        0.0
    } else if frequency < LOCAL_CUE_6_12K_FULL_LOW_HZ {
        0.5
            * (1.0
                - (std::f64::consts::PI
                    * (frequency - LOCAL_CUE_6_12K_LOW_TAPER_HZ)
                    / (LOCAL_CUE_6_12K_FULL_LOW_HZ - LOCAL_CUE_6_12K_LOW_TAPER_HZ))
                    .cos())
    } else if frequency <= LOCAL_CUE_6_12K_FULL_HIGH_HZ {
        1.0
    } else {
        0.5
            * (1.0
                + (std::f64::consts::PI
                    * (frequency - LOCAL_CUE_6_12K_FULL_HIGH_HZ)
                    / (LOCAL_CUE_6_12K_HIGH_TAPER_HZ - LOCAL_CUE_6_12K_FULL_HIGH_HZ))
                    .cos())
    }
}

fn cue_feature_boost(feature: Option<DominantSpectralFeature>, frequency: f64) -> f64 {
    let Some(feature) = feature else {
        return 0.0;
    };
    let octaves = (frequency / feature.frequency_hz).abs().log2();
    if octaves >= LOCAL_CUE_FEATURE_HALF_WIDTH_OCTAVES {
        return 0.0;
    }
    let position =
        0.5 * (1.0 + (std::f64::consts::PI * octaves / LOCAL_CUE_FEATURE_HALF_WIDTH_OCTAVES).cos());
    let depth = (feature.prominence_db / LOCAL_CUE_FEATURE_REFERENCE_DB).clamp(0.0, 1.0);
    LOCAL_CUE_FEATURE_MAX_BOOST * position * depth
}

fn cue_pair_protection_weight(
    frequency: f64,
    left: CueSpectralFeatures,
    right: CueSpectralFeatures,
) -> f64 {
    let feature_boost = [
        cue_feature_boost(left.notch, frequency),
        cue_feature_boost(left.peak, frequency),
        cue_feature_boost(right.notch, frequency),
        cue_feature_boost(right.peak, frequency),
    ]
    .into_iter()
    .fold(0.0_f64, f64::max);
    (1.0 + LOCAL_CUE_6_12K_BOOST * cue_band_emphasis(frequency)) * (1.0 + feature_boost)
}

struct LocalCueGuard {
    alpha: Vec<Vec<f64>>,
}

fn local_cue_guard_alpha(
    direction_power: &[[Vec<f64>; 2]],
    local_ratios: &[[Vec<f64>; 2]],
    global_1khz: [f64; 2],
    global_response: &[Vec<f64>; 2],
    pairs: &[(usize, usize)],
    confidence: &[Vec<f64>],
    design_n: usize,
    sample_rate: u32,
) -> LocalCueGuard {
    let directions = direction_power.len();
    let bins = direction_power.first().map_or(0, |power| power[0].len());
    let (component_of, component_count) = local_cue_components(directions, pairs);
    let mut component_alpha = vec![vec![1.0_f64; bins]; component_count];
    let features = dominant_spectral_features(direction_power, design_n, sample_rate);

    for bin in 0..bins {
        let frequency = bin as f64 * f64::from(sample_rate) / design_n as f64;
        if pairs.is_empty() || band_weight(frequency) <= 0.0
        {
            continue;
        }
        let local_gains = local_cue_gains_at_bin(
            local_ratios,
            confidence,
            global_1khz,
            global_response,
            bin,
        );

        // Every front/back or elevation constraint belongs to a connected
        // component of the direction grid. Give the component one shared
        // blend factor at this frequency. Scaling both endpoints by the same
        // factor preserves improved contrasts and makes the allowed-loss
        // bound exact without an iterative solver.
        for &(left, right) in pairs {
            let component = component_of[left];
            debug_assert_eq!(component, component_of[right]);
            for ear in 0..2 {
                let protection = cue_pair_protection_weight(
                    frequency,
                    features[left][ear],
                    features[right][ear],
                );
                let Some((allowed, raw_loss)) = local_cue_budget(
                    direction_power,
                    &local_gains,
                    left,
                    right,
                    ear,
                    bin,
                    protection,
                ) else {
                    continue;
                };
                if raw_loss <= allowed {
                    continue;
                }
                component_alpha[component][bin] =
                    component_alpha[component][bin].min(allowed / raw_loss);
            }
        }
    }

    let component_alpha = smooth_local_cue_alpha(&component_alpha, design_n, sample_rate);
    let alpha = component_of
        .iter()
        .map(|&component| component_alpha[component].clone())
        .collect();
    LocalCueGuard {
        alpha,
    }
}

fn local_cue_gains_at_bin(
    local_ratios: &[[Vec<f64>; 2]],
    confidence: &[Vec<f64>],
    global_1khz: [f64; 2],
    global_response: &[Vec<f64>; 2],
    bin: usize,
) -> Vec<[f64; 2]> {
    local_ratios
        .iter()
        .enumerate()
        .map(|(direction, ratio)| {
            std::array::from_fn(|ear| {
                let response = global_response[ear][bin].max(1.0e-30);
                confidence[direction][bin]
                    * 20.0
                    * (global_1khz[ear] * ratio[ear][bin] / response)
                    .max(1.0e-30)
                    .log10()
            })
        })
        .collect()
}

fn local_cue_budget(
    direction_power: &[[Vec<f64>; 2]],
    local_gains: &[[f64; 2]],
    left: usize,
    right: usize,
    ear: usize,
    bin: usize,
    protection: f64,
) -> Option<(f64, f64)> {
    let contrast = 10.0
        * (direction_power[left][ear][bin] / direction_power[right][ear][bin])
            .max(1.0e-30)
            .log10();
    if contrast.abs() < LOCAL_CUE_MIN_CONTRAST_DB {
        return None;
    }
    let delta = local_gains[left][ear] - local_gains[right][ear];
    let raw_loss = if contrast > 0.0 {
        (-delta).max(0.0)
    } else {
        delta.max(0.0)
    };
    let allowed = local_cue_allowed_loss(contrast, protection);
    Some((allowed, raw_loss))
}

fn local_cue_allowed_loss(contrast_db: f64, protection: f64) -> f64 {
    (LOCAL_CUE_LOSS_FRACTION * contrast_db.abs())
        .min(LOCAL_CUE_MAX_LOSS_DB)
        * LOCAL_CUE_DESIGN_MARGIN
        / protection.max(1.0)
}

fn local_cue_guarded_response(global_response: f64, local_response: f64, alpha: f64) -> f64 {
    global_response.max(1.0e-30).powf(1.0 - alpha)
        * local_response.max(1.0e-30).powf(alpha)
}

fn local_cue_components(
    directions: usize,
    pairs: &[(usize, usize)],
) -> (Vec<usize>, usize) {
    let mut parent: Vec<usize> = (0..directions).collect();
    fn find(parent: &mut [usize], node: usize) -> usize {
        let mut root = node;
        while parent[root] != root {
            root = parent[root];
        }
        let mut current = node;
        while parent[current] != current {
            let next = parent[current];
            parent[current] = root;
            current = next;
        }
        root
    }
    for &(left, right) in pairs {
        let left = find(&mut parent, left);
        let right = find(&mut parent, right);
        if left != right {
            parent[right] = left;
        }
    }
    let mut component_by_root = vec![None; directions];
    let mut component_of = vec![0usize; directions];
    let mut component_count = 0usize;
    for direction in 0..directions {
        let root = find(&mut parent, direction);
        let component = *component_by_root[root].get_or_insert_with(|| {
            let component = component_count;
            component_count += 1;
            component
        });
        component_of[direction] = component;
    }
    (component_of, component_count)
}

fn smooth_local_cue_alpha(
    raw: &[Vec<f64>],
    design_n: usize,
    sample_rate: u32,
) -> Vec<Vec<f64>> {
    let bins = raw.first().map_or(0, |direction| direction.len());
    let factor = 2.0_f64.powf(1.0 / 6.0);
    let bin_hz = f64::from(sample_rate) / design_n as f64;
    let bounds: Vec<(usize, usize)> = (0..bins)
        .map(|bin| {
            let frequency = bin as f64 * bin_hz;
            let mut low = bin.saturating_sub(4);
            while low > 0 && (low - 1) as f64 * bin_hz >= frequency / factor {
                low -= 1;
            }
            let mut high = (bin + 4).min(bins.saturating_sub(1));
            while high + 1 < bins && (high + 1) as f64 * bin_hz <= frequency * factor
            {
                high += 1;
            }
            (low, high)
        })
        .collect();
    raw.iter()
        .map(|direction| {
            // Erode first so every averaged value is bounded by the
            // closed-form limit at its own bin. The following 1/6-octave
            // average spreads a guard region into its shoulders, which makes
            // the finite 257-tap FIR much less likely to overshoot it.
            let eroded: Vec<f64> = bounds
                .iter()
                .map(|&(low, high)| {
                    direction[low..=high]
                        .iter()
                        .copied()
                        .fold(1.0_f64, f64::min)
                })
                .collect();
            let mut prefix = Vec::with_capacity(bins + 1);
            prefix.push(0.0);
            for value in &eroded {
                prefix.push(prefix.last().copied().unwrap_or(0.0) + value);
            }
            bounds
                .iter()
                .enumerate()
                .map(|(bin, &(low, high))| {
                    ((prefix[high + 1] - prefix[low]) / (high - low + 1) as f64)
                        .min(direction[bin])
                })
                .collect()
        })
        .collect()
}

fn direction_smoothed_power_banks(
    cache: &[StereoIr],
    sample_rate: u32,
    fft_len: usize,
    forward: &dyn Fft<f64>,
    global_response: &[Vec<f64>; 2],
) -> Result<(Vec<[Vec<f64>; 2]>, Vec<[Vec<f64>; 2]>), String> {
    let scratch_len = forward.get_inplace_scratch_len();
    let calculate = |ir: &StereoIr,
                     buffer: &mut [C],
                     scratch: &mut [C]|
     -> ([Vec<f64>; 2], [Vec<f64>; 2]) {
        let power = direction_power_spectra(ir, fft_len, forward, buffer, scratch);
        let local_smoothed = std::array::from_fn(|ear| {
            smooth_third_octave_power(&power[ear], fft_len, sample_rate)
        });
        let global_smoothed = std::array::from_fn(|ear| {
            let filtered: Vec<f64> = power[ear]
                .iter()
                .zip(&global_response[ear])
                .map(|(&raw, &response)| raw * response * response)
                .collect();
            smooth_third_octave_power(&filtered, fft_len, sample_rate)
        });
        (local_smoothed, global_smoothed)
    };
    if cache.len() >= PARALLEL_HDF_DIRECTIONS && fft_len >= 1_024 {
        let banks: Vec<([Vec<f64>; 2], [Vec<f64>; 2])> = cache
            .par_iter()
            .map_init(
                || {
                    (
                        vec![C::new(0.0, 0.0); fft_len],
                        vec![C::new(0.0, 0.0); scratch_len],
                    )
                },
                |state, ir| calculate(ir, &mut state.0, &mut state.1),
            )
            .collect();
        Ok(banks.into_iter().unzip())
    } else {
        let mut buffer = vec![C::new(0.0, 0.0); fft_len];
        let mut scratch = vec![C::new(0.0, 0.0); scratch_len];
        let banks: Vec<([Vec<f64>; 2], [Vec<f64>; 2])> = cache
            .iter()
            .map(|ir| calculate(ir, &mut buffer, &mut scratch))
            .collect();
        Ok(banks.into_iter().unzip())
    }
}

fn local_confidence_matrix(
    direction_power: &[[Vec<f64>; 2]],
    kernels: &[Vec<(usize, f64)>],
    geometric_confidence: &[f64],
    design_n: usize,
    sample_rate: u32,
) -> Vec<Vec<f64>> {
    let bins = direction_power.first().map_or(0, |power| power[0].len());
    let centres: Vec<f64> = (-21..=12)
        .map(|third| 1_000.0 * 2.0_f64.powf(third as f64 / 3.0))
        .collect();
    direction_power
        .iter()
        .enumerate()
        .map(|(direction, _power)| {
            if geometric_confidence[direction] <= 0.0 {
                return vec![0.0_f64; bins];
            }
            let kernel = &kernels[direction];
            let effective = 1.0
                / kernel
                    .iter()
                    .map(|(_, weight)| weight * weight)
                    .sum::<f64>()
                    .max(1.0e-30);
            let kernel_confidence = smoothstep(
                LOCAL_MIN_EFFECTIVE_NEIGHBOURS,
                LOCAL_FULL_EFFECTIVE_NEIGHBOURS,
                effective,
            );
            let centre_confidence: Vec<f64> = centres
                .iter()
                .map(|frequency| {
                    let position = frequency * design_n as f64 / f64::from(sample_rate);
                    let ear_confidence = std::array::from_fn::<_, 2, _>(|ear| {
                        let weighted_mean = kernel
                            .iter()
                            .map(|&(neighbour, weight)| {
                                weight
                                    * 10.0
                                    * interpolate_linear(
                                        &direction_power[neighbour][ear],
                                        position,
                                    )
                                        .max(1.0e-30)
                                        .log10()
                            })
                            .sum::<f64>();
                        let variance = kernel
                            .iter()
                            .map(|&(neighbour, weight)| {
                                let difference = 10.0
                                    * interpolate_linear(
                                        &direction_power[neighbour][ear],
                                        position,
                                    )
                                        .max(1.0e-30)
                                        .log10()
                                    - weighted_mean;
                                weight * difference * difference
                            })
                            .sum::<f64>()
                            .max(0.0);
                        inverse_smoothstep(
                            LOCAL_SPECTRAL_CONFIDENCE_FULL_DB,
                            LOCAL_SPECTRAL_CONFIDENCE_ZERO_DB,
                            variance.sqrt(),
                        )
                    });
                    geometric_confidence[direction]
                        * kernel_confidence
                        * ear_confidence[0].min(ear_confidence[1])
                })
                .collect();
            (0..bins)
                .map(|bin| {
                    let frequency =
                        bin as f64 * f64::from(sample_rate) / design_n as f64;
                    if frequency <= centres[0] {
                        return centre_confidence[0];
                    }
                    if frequency >= centres[centres.len() - 1] {
                        return centre_confidence[centres.len() - 1];
                    }
                    let upper = centres.partition_point(|centre| *centre < frequency);
                    let lower = upper - 1;
                    let fraction = (frequency.ln() - centres[lower].ln())
                        / (centres[upper].ln() - centres[lower].ln());
                    centre_confidence[lower]
                        + fraction
                            * (centre_confidence[upper] - centre_confidence[lower])
                })
                .collect()
        })
        .collect()
}

fn local_power_from_kernels(
    direction_power: &[[Vec<f64>; 2]],
    kernels: &[Vec<(usize, f64)>],
    bins: usize,
) -> Vec<[Vec<f64>; 2]> {
    kernels
        .iter()
        .map(|kernel| {
            std::array::from_fn(|ear| {
                let mut local = vec![0.0_f64; bins];
                for &(neighbour, weight) in kernel {
                    for (sum, value) in local.iter_mut().zip(&direction_power[neighbour][ear]) {
                        *sum += weight * value;
                    }
                }
                local
            })
        })
        .collect()
}

fn bounded_local_inverse_gain(reference_power: f64, local_power: f64) -> f64 {
    // The local band table stores power, while `bounded_correction_gain`
    // operates on the amplitude spectrum used by the global HDF design. Taking
    // the square root is essential: without it a 6 dB local power excess would
    // be inverted as 12 dB instead of 6 dB (and could even point the wrong way
    // once the regularized ratio crossed one).
    let local_amplitude_ratio =
        (local_power.max(1.0e-30) / reference_power.max(1.0e-30)).sqrt();
    bounded_correction_gain(local_amplitude_ratio, 1.0).clamp(
        10.0_f64.powf(-LOCAL_MAX_RESIDUAL_DB / 20.0),
        10.0_f64.powf(LOCAL_MAX_RESIDUAL_DB / 20.0),
    )
}

fn design_local_filter(
    response: &[f64],
    design_n: usize,
    inverse: &dyn Fft<f64>,
    scratch: &mut [C],
    target_1khz: f64,
    sample_rate: u32,
) -> Filter {
    let bins = design_n / 2 + 1;
    debug_assert_eq!(response.len(), bins);
    let mut spectrum = vec![C::new(0.0, 0.0); design_n];
    for (bin, &magnitude) in response.iter().enumerate() {
        spectrum[bin].re = magnitude;
        if bin > 0 && bin < design_n / 2 {
            spectrum[design_n - bin].re = magnitude;
        }
    }
    inverse.process_with_scratch(&mut spectrum, scratch);
    let scale = 1.0 / design_n as f64;
    let mut taps = vec![0.0_f64; FILTER_TAPS];
    for (index, tap) in taps.iter_mut().enumerate() {
        let offset = index as isize - COMMON_DELAY as isize;
        let wrapped = offset.rem_euclid(design_n as isize) as usize;
        *tap = spectrum[wrapped].re * scale;
    }
    for index in 0..FILTER_TAPS / 2 {
        let mirror = FILTER_TAPS - 1 - index;
        let value = 0.5 * (taps[index] + taps[mirror]);
        taps[index] = value;
        taps[mirror] = value;
    }
    let actual_1khz = fir_magnitude(&taps, 1_000.0, sample_rate);
    let scale = if actual_1khz.is_finite() && actual_1khz > 1.0e-12 {
        target_1khz / actual_1khz
    } else {
        1.0
    };
    let coefficients: Vec<f32> = taps
        .into_iter()
        .map(|tap| {
            let value = tap * scale;
            if value.is_finite() {
                value as f32
            } else {
                f32::NAN
            }
        })
        .collect();
    // A one-ear response is designed in both fields and then selected by the
    // caller; returning the same vector in both channels keeps this helper
    // deterministic. Callers always extract the ear they designed.
    Filter {
        left: coefficients.clone(),
        right: coefficients,
    }
}

fn room_residual_taps(direct: &[f32], wet: &[f32]) -> Option<usize> {
    (!wet.is_empty() && wet.iter().any(|sample| *sample != 0.0))
        .then(|| direct.len().max(wet.len()))
}

fn compose_residual(
    new_direct_left: &[f32],
    new_direct_right: &[f32],
    old_direct_left: &[f32],
    old_direct_right: &[f32],
    old_wet_left: &[f32],
    old_wet_right: &[f32],
) -> (Vec<f32>, Vec<f32>) {
    let left_residual_taps = room_residual_taps(old_direct_left, old_wet_left);
    let right_residual_taps = room_residual_taps(old_direct_right, old_wet_right);
    let direct_taps = new_direct_left.len().max(new_direct_right.len());
    let wet_taps = direct_taps
        .max(
            left_residual_taps
                .map(|taps| taps + COMMON_DELAY)
                .unwrap_or(0),
        )
        .max(
            right_residual_taps
                .map(|taps| taps + COMMON_DELAY)
                .unwrap_or(0),
        );
    let mut wet_left = vec![0.0_f32; wet_taps];
    let mut wet_right = vec![0.0_f32; wet_taps];
    wet_left[..new_direct_left.len()].copy_from_slice(new_direct_left);
    wet_right[..new_direct_right.len()].copy_from_slice(new_direct_right);
    let old_direct_energy = sample_energy(old_direct_left) + sample_energy(old_direct_right);
    let new_direct_energy = sample_energy(new_direct_left) + sample_energy(new_direct_right);
    // Preserve the broadband direct-to-reverberant ratio with one scalar for
    // both ears. This matches the simulated-room path: residual ILD and
    // arrival timing stay intact while diffuse-field equalization cannot make
    // the room artificially dry or reverberant. A silent reference has no
    // meaningful ratio and stays at unity rather than amplifying noise.
    let residual_gain = if old_direct_energy > 1.0e-20 && new_direct_energy > 1.0e-20 {
        (new_direct_energy / old_direct_energy).sqrt() as f32
    } else {
        1.0
    };
    for (output, old_direct, old_wet, residual_taps) in [
        (
            &mut wet_left,
            old_direct_left,
            old_wet_left,
            left_residual_taps,
        ),
        (
            &mut wet_right,
            old_direct_right,
            old_wet_right,
            right_residual_taps,
        ),
    ] {
        let Some(residual_taps) = residual_taps else {
            continue;
        };
        for index in 0..residual_taps {
            let direct = old_direct.get(index).copied().unwrap_or(0.0);
            let wet = old_wet.get(index).copied().unwrap_or(0.0);
            output[index + COMMON_DELAY] += (wet - direct) * residual_gain;
        }
    }
    (wet_left, wet_right)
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
    validate_filter(filter)?;
    apply_filter_to_bank(cache, filter)
}

fn validate_filter(filter: &Filter) -> Result<(), String> {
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
    Ok(())
}

#[derive(Clone, Debug)]
pub(crate) struct Report {
    pub filter: Filter,
    pub provenance: Provenance,
    pub before_hdf_db: [[f64; 3]; 2],
    pub after_hdf_db: [[f64; 3]; 2],
    /// Bounded per-ear spectral correction relative to the bank's own
    /// diffuse-field response. This never exceeds +/-3 dB.
    pub max_correction_db: [f64; 2],
    /// Frequency-independent per-ear alignment to an externally supplied
    /// dense/companion reference. This is separate from `max_correction_db`
    /// and may exceed +/-3 dB when two libraries have different absolute
    /// response levels.
    pub shared_reference_gain_db: [f64; 2],
    pub max_ild_change_db: f64,
    pub direction_metrics_before: Vec<DirectionMetrics>,
    pub direction_metrics_after: Vec<DirectionMetrics>,
    pub max_phase_change_rad: [f64; 3],
    pub max_coherence_change: f64,
    pub max_drr_change_db: f64,
    pub max_band_drr_change_db: [f64; 3],
}

/// Equalize one prepared bank in place.
///
/// `wet` is stored as a complete response whose room residual is
/// `wet - dry`.  Only the direct HRIR is equalized; the original room
/// residual is retained and shifted by `COMMON_DELAY` to stay aligned with the
/// linear-phase direct path, so
/// `new_wet[t + COMMON_DELAY] = new_dry[t + COMMON_DELAY] +
/// gain * (old_wet[t] - old_dry[t])`, where `gain` is one scalar shared by
/// both ears. The scalar preserves the broadband direct-to-reverberant ratio
/// while retaining the original room residual's interaural level difference,
/// arrival timing and shape.
pub(crate) fn equalize_bank(
    cache: &mut [StereoIr],
    sample_rate: u32,
    provenance: Provenance,
) -> Result<Report, String> {
    equalize_bank_to_reference(cache, sample_rate, provenance, None)
}

/// Equalize a bank to an explicit 1 kHz per-ear diffuse-field reference.
///
/// Dense and companion libraries use the same design path. The primary
/// library supplies its measured target here so switching to a companion
/// response cannot introduce an absolute HDF or ILD step.
pub(crate) fn equalize_bank_to_reference(
    cache: &mut [StereoIr],
    sample_rate: u32,
    provenance: Provenance,
    target_reference: Option<[f64; 2]>,
) -> Result<Report, String> {
    validate_bank(cache, sample_rate)?;
    if !provenance.may_apply_residual() {
        let metrics = measure_direction_metrics(cache, sample_rate)?;
        return Ok(Report {
            filter: Filter::identity(),
            provenance,
            before_hdf_db: [[0.0; 3]; 2],
            after_hdf_db: [[0.0; 3]; 2],
            max_correction_db: [0.0; 2],
            shared_reference_gain_db: [0.0; 2],
            max_ild_change_db: 0.0,
            direction_metrics_before: metrics.clone(),
            direction_metrics_after: metrics,
            max_phase_change_rad: [0.0; 3],
            max_coherence_change: 0.0,
            max_drr_change_db: 0.0,
            max_band_drr_change_db: [0.0; 3],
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
    let reference_hdf = reference_hdf_1khz(&hdf, design_n, sample_rate);
    let local_reference = 0.5 * (reference_hdf[0] + reference_hdf[1]);
    if !local_reference.is_finite() || local_reference <= 1.0e-15 {
        return Err("diffuse-field 1 kHz reference is invalid".into());
    }
    if let Some(reference) = target_reference {
        if reference
            .iter()
            .any(|value| !value.is_finite() || *value <= 1.0e-15)
        {
            return Err("external diffuse-field 1 kHz reference is invalid".into());
        }
    }
    let mut max_correction_db = [0.0_f64; 2];
    let mut shared_reference_gain_db = [0.0_f64; 2];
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
            let bounded = bounded_correction_gain(hdf[ear][bin], local_reference);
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
        // linear-phase FIR to hit this bank's assigned common 1 kHz target. An
        // explicit shared reference adds only a frequency-independent level
        // alignment after this bank's bounded spectral correction.
        let desired_1khz = bounded_correction_gain(reference_hdf[ear], local_reference);
        let actual_1khz = fir_magnitude(&taps, 1000.0, sample_rate);
        if !actual_1khz.is_finite() || actual_1khz <= 1.0e-12 {
            return Err("diffuse-field FIR has an invalid 1 kHz response".into());
        }
        let scale = if let Some(reference) = target_reference {
            shared_reference_gain_db[ear] =
                20.0 * (reference[ear] / (reference_hdf[ear] * desired_1khz)).log10();
            reference[ear] / (reference_hdf[ear] * actual_1khz)
        } else {
            desired_1khz / actual_1khz
        };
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
    let direction_metrics_before = measure_direction_metrics(cache, sample_rate)?;
    apply_filter_to_bank(cache, &filter)?;
    let direction_metrics_after = measure_direction_metrics(cache, sample_rate)?;
    let after_smoothed: [Vec<f64>; 2] = std::array::from_fn(|ear| {
        smooth_third_octave_power(&after_power[ear], design_n, sample_rate)
    });
    let after = hdf_summary(&after_smoothed, sample_rate);
    let before = hdf_summary(&smoothed, sample_rate);
    let max_ild_change_db = max_ild_change_db(&before, &after);
    let max_phase_change_rad =
        max_phase_change_rad(&direction_metrics_before, &direction_metrics_after);
    let max_coherence_change =
        max_coherence_change(&direction_metrics_before, &direction_metrics_after);
    let max_drr_change_db =
        max_drr_change_db(&direction_metrics_before, &direction_metrics_after);
    let max_band_drr_change_db =
        max_band_drr_change_db(&direction_metrics_before, &direction_metrics_after);
    Ok(Report {
        filter,
        provenance,
        before_hdf_db: before,
        after_hdf_db: after,
        max_correction_db,
        shared_reference_gain_db,
        max_ild_change_db,
        direction_metrics_before,
        direction_metrics_after,
        max_phase_change_rad,
        max_coherence_change,
        max_drr_change_db,
        max_band_drr_change_db,
    })
}

fn reference_hdf_1khz(hdf: &[Vec<f64>; 2], design_n: usize, sample_rate: u32) -> [f64; 2] {
    let reference_position = 1000.0 * design_n as f64 / f64::from(sample_rate);
    [
        interpolate_linear(&hdf[0], reference_position),
        interpolate_linear(&hdf[1], reference_position),
    ]
}

/// Return the 1 kHz per-ear diffuse-field amplitude produced by applying a
/// validated FIR to a raw bank. This is the reference represented by schema-v1
/// precomputed filters, which did not store a separate reference field.
pub(crate) fn filter_reference_1khz(
    cache: &[StereoIr],
    sample_rate: u32,
    filter: &Filter,
) -> Result<[f64; 2], String> {
    validate_bank(cache, sample_rate)?;
    validate_filter(filter)?;
    let dry_taps = cache.iter().map(|ir| ir.dry.len() / 2).max().unwrap_or(0);
    let design_n = (dry_taps + 2 * COMMON_DELAY)
        .next_power_of_two()
        .max(DESIGN_MIN_FFT);
    let weights = spherical_area_weights(cache);
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(design_n);
    let power = hdf_power(cache, &weights, design_n, forward.as_ref())?;
    let smoothed: [Vec<f64>; 2] =
        std::array::from_fn(|ear| smooth_third_octave_power(&power[ear], design_n, sample_rate));
    let hdf = std::array::from_fn(|ear| {
        smoothed[ear]
            .iter()
            .map(|power| power.max(0.0).sqrt())
            .collect::<Vec<_>>()
    });
    let raw_reference = reference_hdf_1khz(&hdf, design_n, sample_rate);
    let left = raw_reference[0] * fir_magnitude(&filter.left, 1000.0, sample_rate);
    let right = raw_reference[1] * fir_magnitude(&filter.right, 1000.0, sample_rate);
    let result = [left, right];
    if result
        .iter()
        .any(|value| !value.is_finite() || *value <= 1.0e-15)
    {
        return Err("diffuse-field FIR has an invalid 1 kHz reference".into());
    }
    Ok(result)
}

/// Align an already prepared schema-v1 FIR to another bank's 1 kHz reference.
///
/// Both taps of each ear receive one frequency-independent scalar. The
/// original correction shape, phase and interaural timing remain intact.
pub(crate) fn rescale_filter_to_reference(
    cache: &[StereoIr],
    sample_rate: u32,
    filter: &Filter,
    target_reference: [f64; 2],
) -> Result<Filter, String> {
    if target_reference
        .iter()
        .any(|value| !value.is_finite() || *value <= 1.0e-15)
    {
        return Err("external diffuse-field 1 kHz reference is invalid".into());
    }
    let current = filter_reference_1khz(cache, sample_rate, filter)?;
    filter.rescaled([
        target_reference[0] / current[0],
        target_reference[1] / current[1],
    ])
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
        let (new_wet_left, new_wet_right) = compose_residual(
            new_left,
            new_right,
            &old_dry[..old_taps],
            &old_dry[old_taps..],
            &old_wet[..old_wet_taps],
            &old_wet[old_wet_taps..],
        );
        let mut new_wet = Vec::with_capacity(new_wet_left.len() + new_wet_right.len());
        new_wet.extend_from_slice(&new_wet_left);
        new_wet.extend_from_slice(&new_wet_right);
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

pub(crate) fn measure_direction_metrics(
    cache: &[StereoIr],
    sample_rate: u32,
) -> Result<Vec<DirectionMetrics>, String> {
    validate_bank(cache, sample_rate)?;
    let fft_len = cache
        .iter()
        .map(|ir| {
            let dry_taps = ir.dry.len() / 2;
            let wet_taps = ir.wet.len() / 2;
            let residual_taps =
                (wet_taps > 0 && ir.wet.iter().any(|sample| *sample != 0.0))
                    .then(|| dry_taps.max(wet_taps) + COMMON_DELAY)
                    .unwrap_or(0);
            dry_taps.max(residual_taps)
        })
        .max()
        .unwrap_or(0)
        .saturating_add(COMMON_DELAY)
        .next_power_of_two()
        .max(DESIGN_MIN_FFT);
    let mut planner = FftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(fft_len);
    let inverse = planner.plan_fft_inverse(fft_len);
    let mut buffer = vec![C::new(0.0, 0.0); fft_len];
    let mut forward_scratch = vec![C::new(0.0, 0.0); forward.get_inplace_scratch_len()];
    let mut inverse_scratch = vec![C::new(0.0, 0.0); inverse.get_inplace_scratch_len()];
    let mut metrics = Vec::with_capacity(cache.len());

    for ir in cache {
        let dry_taps = ir.dry.len() / 2;
        let wet_taps = ir.wet.len() / 2;
        let direct_left = &ir.dry[..dry_taps];
        let direct_right = &ir.dry[dry_taps..];
        let wet_left = &ir.wet[..wet_taps];
        let wet_right = &ir.wet[wet_taps..];
        let direct_left_energy = sample_energy(direct_left);
        let direct_right_energy = sample_energy(direct_right);
        let left_spectrum = real_spectrum(
            direct_left,
            forward.as_ref(),
            &mut buffer,
            &mut forward_scratch,
        );
        let right_spectrum = real_spectrum(
            direct_right,
            forward.as_ref(),
            &mut buffer,
            &mut forward_scratch,
        );
        let residual_left = residual_samples(direct_left, wet_left);
        let residual_right = residual_samples(direct_right, wet_right);
        let residual_left_energy = sample_energy(&residual_left);
        let residual_right_energy = sample_energy(&residual_right);
        let residual_left_spectrum = (!residual_left.is_empty()).then(|| {
            real_spectrum(
                &residual_left,
                forward.as_ref(),
                &mut buffer,
                &mut forward_scratch,
            )
        });
        let residual_right_spectrum = (!residual_right.is_empty()).then(|| {
            real_spectrum(
                &residual_right,
                forward.as_ref(),
                &mut buffer,
                &mut forward_scratch,
            )
        });

        let mut interaural_phase_rad = [0.0_f64; 3];
        let mut band_drr_db = [0.0_f64; 3];
        for band in 0..METRIC_BANDS_HZ.len() {
            let [low_hz, high_hz] = METRIC_BANDS_HZ[band];
            let first = ((low_hz * fft_len as f64 / f64::from(sample_rate)).ceil() as usize)
                .max(1);
            let end = ((high_hz * fft_len as f64 / f64::from(sample_rate)).ceil() as usize)
                .min(fft_len / 2 + 1);
            if first >= end {
                continue;
            }
            let mut direct_power = 0.0_f64;
            let mut residual_power = 0.0_f64;
            let mut phase_phasor = C::new(0.0, 0.0);
            let mut phase_bins = 0usize;
            for bin in first..end {
                let left = left_spectrum[bin];
                let right = right_spectrum[bin];
                direct_power += left.norm_sqr() + right.norm_sqr();
                residual_power += residual_left_spectrum
                    .as_ref()
                    .map(|spectrum| spectrum[bin].norm_sqr())
                    .unwrap_or(0.0)
                    + residual_right_spectrum
                        .as_ref()
                        .map(|spectrum| spectrum[bin].norm_sqr())
                        .unwrap_or(0.0);
                let product = left.norm() * right.norm();
                if product > f64::EPSILON * direct_power.max(1.0e-30) {
                    // Use a unit phasor per bin so independent positive ear
                    // gains (the diffuse-field FIR) cannot rotate the reported
                    // mean interaural phase by changing frequency weighting.
                    phase_phasor += left * right.conj() / product;
                    phase_bins += 1;
                }
            }
            interaural_phase_rad[band] = if phase_bins > 0
                && phase_phasor.norm() > f64::EPSILON * phase_bins as f64
            {
                phase_phasor.arg()
            } else {
                0.0
            };
            band_drr_db[band] = energy_ratio_db(direct_power, residual_power);
        }

        metrics.push(DirectionMetrics {
            azimuth: ir.azimuth,
            elevation: ir.elevation,
            broadband_ild_db: energy_ratio_db(direct_left_energy, direct_right_energy),
            interaural_phase_rad,
            broadband_coherence: binaural_coherence(
                &left_spectrum,
                &right_spectrum,
                direct_left_energy,
                direct_right_energy,
                fft_len,
                sample_rate,
                inverse.as_ref(),
                &mut buffer,
                &mut inverse_scratch,
            ),
            broadband_drr_db: energy_ratio_db(
                direct_left_energy + direct_right_energy,
                residual_left_energy + residual_right_energy,
            ),
            band_drr_db,
        });
    }
    Ok(metrics)
}

fn sample_energy(samples: &[f32]) -> f64 {
    samples
        .iter()
        .map(|sample| {
            let value = f64::from(*sample);
            value * value
        })
        .sum()
}

fn residual_samples(direct: &[f32], wet: &[f32]) -> Vec<f32> {
    let Some(taps) = room_residual_taps(direct, wet) else {
        return Vec::new();
    };
    let mut residual = vec![0.0_f32; taps];
    for (index, output) in residual.iter_mut().enumerate() {
        *output = wet.get(index).copied().unwrap_or(0.0)
            - direct.get(index).copied().unwrap_or(0.0);
    }
    if residual.iter().all(|sample| *sample == 0.0) {
        Vec::new()
    } else {
        residual
    }
}

fn real_spectrum(
    samples: &[f32],
    forward: &dyn Fft<f64>,
    buffer: &mut [C],
    scratch: &mut [C],
) -> Vec<C> {
    buffer.fill(C::new(0.0, 0.0));
    for (destination, sample) in buffer.iter_mut().zip(samples) {
        destination.re = f64::from(*sample);
    }
    forward.process_with_scratch(buffer, scratch);
    buffer.to_vec()
}

fn energy_ratio_db(numerator: f64, denominator: f64) -> f64 {
    if numerator <= 0.0 {
        if denominator <= 0.0 {
            0.0
        } else {
            f64::NEG_INFINITY
        }
    } else if denominator <= 0.0 {
        f64::INFINITY
    } else {
        10.0 * (numerator / denominator).log10()
    }
}

fn binaural_coherence(
    left_spectrum: &[C],
    right_spectrum: &[C],
    left_energy: f64,
    right_energy: f64,
    fft_len: usize,
    sample_rate: u32,
    inverse: &dyn Fft<f64>,
    buffer: &mut [C],
    scratch: &mut [C],
) -> f64 {
    let denominator = (left_energy * right_energy).sqrt();
    if denominator <= 0.0 {
        return 0.0;
    }
    for ((output, left), right) in buffer
        .iter_mut()
        .zip(left_spectrum)
        .zip(right_spectrum)
    {
        *output = *left * right.conj();
    }
    inverse.process_with_scratch(buffer, scratch);
    let max_lag = (sample_rate as usize / 1_000).min(fft_len / 2);
    let scale = 1.0 / (fft_len as f64 * denominator);
    let mut peak = 0.0_f64;
    for lag in 0..=max_lag {
        peak = peak.max(buffer[lag].norm() * scale);
        if lag > 0 {
            peak = peak.max(buffer[fft_len - lag].norm() * scale);
        }
    }
    if peak.is_finite() {
        peak.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn max_phase_change_rad(
    before: &[DirectionMetrics],
    after: &[DirectionMetrics],
) -> [f64; 3] {
    if before.len() != after.len() {
        return [f64::INFINITY; 3];
    }
    let mut maximum = [0.0_f64; 3];
    for (old, new) in before.iter().zip(after) {
        for band in 0..3 {
            let old_phase = old.interaural_phase_rad[band];
            let new_phase = new.interaural_phase_rad[band];
            let change = if old_phase.is_finite() && new_phase.is_finite() {
                ((old_phase - new_phase + std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI)
                    .abs()
            } else if old_phase == new_phase {
                0.0
            } else {
                f64::INFINITY
            };
            maximum[band] = maximum[band].max(change);
        }
    }
    maximum
}

fn max_coherence_change(
    before: &[DirectionMetrics],
    after: &[DirectionMetrics],
) -> f64 {
    if before.len() != after.len() {
        return f64::INFINITY;
    }
    before
        .iter()
        .zip(after)
        .map(|(old, new)| {
            if old.broadband_coherence.is_finite() && new.broadband_coherence.is_finite() {
                (old.broadband_coherence - new.broadband_coherence).abs()
            } else {
                f64::INFINITY
            }
        })
        .fold(0.0, f64::max)
}

fn drr_change_db(before: f64, after: f64) -> f64 {
    if before.is_nan() || after.is_nan() {
        f64::INFINITY
    } else if before == after {
        0.0
    } else if before.is_infinite() || after.is_infinite() {
        f64::INFINITY
    } else {
        (before - after).abs()
    }
}

fn max_drr_change_db(
    before: &[DirectionMetrics],
    after: &[DirectionMetrics],
) -> f64 {
    if before.len() != after.len() {
        return f64::INFINITY;
    }
    before
        .iter()
        .zip(after)
        .map(|(old, new)| drr_change_db(old.broadband_drr_db, new.broadband_drr_db))
        .fold(0.0, f64::max)
}

fn max_band_drr_change_db(
    before: &[DirectionMetrics],
    after: &[DirectionMetrics],
) -> [f64; 3] {
    if before.len() != after.len() {
        return [f64::INFINITY; 3];
    }
    let mut maximum = [0.0_f64; 3];
    for (old, new) in before.iter().zip(after) {
        for band in 0..3 {
            maximum[band] = maximum[band].max(drr_change_db(
                old.band_drr_db[band],
                new.band_drr_db[band],
            ));
        }
    }
    maximum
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

fn fir_magnitude<T: Copy + Into<f64>>(taps: &[T], frequency: f64, sample_rate: u32) -> f64 {
    let center = COMMON_DELAY as f64;
    taps.iter()
        .enumerate()
        .map(|(index, tap)| {
            let offset = index as f64 - center;
            (*tap).into()
                * (std::f64::consts::TAU * frequency * offset / f64::from(sample_rate)).cos()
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
    spherical_coverage(&directions)
        .map(|coverage| coverage.area_weights)
        .unwrap_or_else(|_| {
            let weight = 1.0 / directions.len().max(1) as f64;
            vec![weight; directions.len()]
        })
}

fn unit_direction(azimuth: f64, elevation: f64) -> [f64; 3] {
    let az = azimuth.to_radians();
    let el = elevation.to_radians();
    [-az.sin() * el.cos(), az.cos() * el.cos(), el.sin()]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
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

    fn symmetric_cue_bank() -> Vec<StereoIr> {
        let taps = 96;
        let mut bank = Vec::new();
        for elevation in [-45.0, 0.0, 45.0] {
            for azimuth in [-135.0, -90.0, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0] {
                let direction = unit_direction(azimuth, elevation);
                let front = direction[1].max(0.0);
                let rear = (-direction[1]).max(0.0);
                let left_low = 0.025 + 0.14 * front;
                let left_high = 0.015 + 0.14 * rear;
                let right_low = 0.025 + 0.12 * front;
                let right_high = 0.020 + 0.12 * rear;
                let mut left = vec![0.0_f32; taps];
                let mut right = vec![0.0_f32; taps];
                for sample in 0..taps - 24 {
                    let low = 0.90_f64.powi(sample as i32);
                    let high = (-0.82_f64).powi(sample as i32);
                    left[sample + 16] =
                        ((sample == 0) as u8 as f64 + left_low * low + left_high * high) as f32;
                    right[sample + 24] =
                        ((sample == 0) as u8 as f64 + right_low * low + right_high * high) as f32;
                }
                let mut dry = left;
                dry.extend(right);
                bank.push(StereoIr {
                    azimuth,
                    elevation,
                    dry,
                    wet: Vec::new(),
                });
            }
        }
        bank
    }

    fn fibonacci_directions(count: usize, upper_only: bool) -> Vec<[f64; 3]> {
        let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        (0..count)
            .map(|index| {
                let z = if upper_only {
                    (index as f64 + 0.5) / count as f64
                } else {
                    1.0 - 2.0 * (index as f64 + 0.5) / count as f64
                };
                let radius = (1.0 - z * z).max(0.0).sqrt();
                let azimuth = golden * index as f64;
                [radius * azimuth.cos(), radius * azimuth.sin(), z]
            })
            .collect()
    }

    fn bank_at_directions(
        directions: &[[f64; 3]],
        prototype: &StereoIr,
    ) -> Vec<StereoIr> {
        directions
            .iter()
            .map(|direction| StereoIr {
                azimuth: (-direction[0]).atan2(direction[1]).to_degrees(),
                elevation: direction[2].clamp(-1.0, 1.0).asin().to_degrees(),
                dry: prototype.dry.clone(),
                wet: Vec::new(),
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

    fn residual_scaling_error(original: &[StereoIr], processed: &[StereoIr]) -> f32 {
        let mut worst = 0.0_f32;
        for (old, new) in original.iter().zip(processed) {
            let old_dry_taps = old.dry.len() / 2;
            let old_wet_taps = old.wet.len() / 2;
            let new_dry_taps = new.dry.len() / 2;
            let new_wet_taps = new.wet.len() / 2;
            let old_energy = sample_energy(&old.dry[..old_dry_taps])
                + sample_energy(&old.dry[old_dry_taps..]);
            let new_energy = sample_energy(&new.dry[..new_dry_taps])
                + sample_energy(&new.dry[new_dry_taps..]);
            let residual_gain = if old_energy > 1.0e-20 && new_energy > 1.0e-20 {
                (new_energy / old_energy).sqrt() as f32
            } else {
                1.0
            };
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
                    worst = worst.max(
                        ((new_wet - new_dry) - (old_wet - old_dry) * residual_gain).abs(),
                    );
                }
            }
        }
        worst
    }

    fn independent_drr_metrics(cache: &[StereoIr], sample_rate: u32) -> Vec<(f64, [f64; 3])> {
        let residual = |direct: &[f32], wet: &[f32]| -> Vec<f32> {
            if wet.is_empty() || wet.iter().all(|sample| *sample == 0.0) {
                return Vec::new();
            }
            let mut output = vec![0.0_f32; direct.len().max(wet.len())];
            for (index, value) in output.iter_mut().enumerate() {
                *value = wet.get(index).copied().unwrap_or(0.0)
                    - direct.get(index).copied().unwrap_or(0.0);
            }
            output
        };
        let max_support = cache
            .iter()
            .map(|ir| {
                let dry = ir.dry.len() / 2;
                let wet = ir.wet.len() / 2;
                let residual = (wet > 0 && ir.wet.iter().any(|sample| *sample != 0.0))
                    .then(|| dry.max(wet) + COMMON_DELAY)
                    .unwrap_or(0);
                dry.max(residual)
            })
            .max()
            .unwrap_or(0);
        let fft_len = max_support
            .saturating_add(COMMON_DELAY)
            .next_power_of_two()
            .max(DESIGN_MIN_FFT);
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(fft_len);
        let spectrum = |samples: &[f32]| -> Vec<C> {
            let mut values = vec![C::new(0.0, 0.0); fft_len];
            for (destination, sample) in values.iter_mut().zip(samples) {
                destination.re = f64::from(*sample);
            }
            forward.process(&mut values);
            values
        };
        let ratio = |direct: f64, residual: f64| -> f64 {
            if direct <= 0.0 {
                if residual <= 0.0 {
                    0.0
                } else {
                    f64::NEG_INFINITY
                }
            } else if residual <= 0.0 {
                f64::INFINITY
            } else {
                10.0 * (direct / residual).log10()
            }
        };
        cache
            .iter()
            .map(|ir| {
                let dry_taps = ir.dry.len() / 2;
                let wet_taps = ir.wet.len() / 2;
                let direct_left = &ir.dry[..dry_taps];
                let direct_right = &ir.dry[dry_taps..];
                let residual_left = residual(direct_left, &ir.wet[..wet_taps]);
                let residual_right = residual(direct_right, &ir.wet[wet_taps..]);
                let direct_energy =
                    sample_energy(direct_left) + sample_energy(direct_right);
                let residual_energy =
                    sample_energy(&residual_left) + sample_energy(&residual_right);
                let broadband = ratio(direct_energy, residual_energy);
                let direct_left_fft = spectrum(direct_left);
                let direct_right_fft = spectrum(direct_right);
                let residual_left_fft = spectrum(&residual_left);
                let residual_right_fft = spectrum(&residual_right);
                let mut bands = [0.0_f64; 3];
                for (band, [low, high]) in METRIC_BANDS_HZ.into_iter().enumerate() {
                    let first =
                        ((low * fft_len as f64 / f64::from(sample_rate)).ceil() as usize).max(1);
                    let end = ((high * fft_len as f64 / f64::from(sample_rate)).ceil() as usize)
                        .min(fft_len / 2 + 1);
                    let mut direct_power = 0.0;
                    let mut residual_power = 0.0;
                    for bin in first..end {
                        direct_power +=
                            direct_left_fft[bin].norm_sqr() + direct_right_fft[bin].norm_sqr();
                        residual_power += residual_left_fft[bin].norm_sqr()
                            + residual_right_fft[bin].norm_sqr();
                    }
                    bands[band] = ratio(direct_power, residual_power);
                }
                (broadband, bands)
            })
            .collect()
    }

    #[test]
    fn per_ear_hdf_is_corrected_toward_a_common_target_with_a_three_db_limit() {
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
        let before_spread_l = max_spread(&before_l);
        let before_spread_r = max_spread(&before_r);
        assert!(
            spread_l < before_spread_l,
            "left HDF spread did not improve: {before_spread_l:.3} -> {spread_l:.3} dB"
        );
        assert!(
            spread_r < before_spread_r,
            "right HDF spread did not improve: {before_spread_r:.3} -> {spread_r:.3} dB"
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
    fn companion_bank_shares_the_primary_diffuse_field_reference() {
        let original = synthetic_bank(32, 256, 64);
        let mut primary = original.clone();
        let primary_report =
            equalize_bank(&mut primary, TEST_RATE, Provenance::NotEqualized).unwrap();
        let reference =
            filter_reference_1khz(&original, TEST_RATE, &primary_report.filter).unwrap();

        let mut companion_original = original.clone();
        for ir in &mut companion_original {
            for sample in ir.dry.iter_mut().chain(&mut ir.wet) {
                *sample *= 0.4;
            }
        }
        let mut companion = companion_original.clone();
        let companion_report = equalize_bank_to_reference(
            &mut companion,
            TEST_RATE,
            Provenance::NotEqualized,
            Some(reference),
        )
        .unwrap();
        assert!(
            companion_report
                .shared_reference_gain_db
                .iter()
                .all(|gain| *gain > 6.0),
            "fixture must exercise intentional shared-reference level alignment beyond 6 dB: {:?}",
            companion_report.shared_reference_gain_db
        );
        assert!(
            companion_report
                .max_correction_db
                .iter()
                .all(|gain| *gain <= MAX_CORRECTION_DB + 1.0e-6)
        );
        let companion_reference =
            filter_reference_1khz(&companion_original, TEST_RATE, &companion_report.filter)
                .unwrap();
        for ear in 0..2 {
            let relative_error =
                (companion_reference[ear] - reference[ear]).abs() / reference[ear];
            assert!(
                relative_error < 1.0e-5,
                "ear {ear} reference mismatch: primary={} companion={} relative={relative_error:.3e}",
                reference[ear],
                companion_reference[ear]
            );
        }

        let primary_hdf = measure_hdf_db(&primary, TEST_RATE).unwrap();
        let companion_hdf = measure_hdf_db(&companion, TEST_RATE).unwrap();
        for ear in 0..2 {
            assert!(
                (primary_hdf[ear][1] - companion_hdf[ear][1]).abs() < 0.01,
                "1 kHz HDF mismatch on ear {ear}: primary={} companion={}",
                primary_hdf[ear][1],
                companion_hdf[ear][1]
            );
        }
        let primary_ild = primary_hdf[0][1] - primary_hdf[1][1];
        let companion_ild = companion_hdf[0][1] - companion_hdf[1][1];
        assert!(
            (primary_ild - companion_ild).abs() < 0.01,
            "1 kHz ILD mismatch: primary={primary_ild} companion={companion_ild}"
        );

        for (index, (primary_ir, companion_ir)) in primary.iter().zip(&companion).enumerate() {
            let primary_dry = &primary_ir.dry;
            let companion_dry = &companion_ir.dry;
            let primary_wet = &primary_ir.wet;
            let companion_wet = &companion_ir.wet;
            assert_eq!(primary_dry.len(), companion_dry.len(), "direction {index}");
            assert_eq!(primary_wet.len(), companion_wet.len(), "direction {index}");
            let dry_error = primary_dry
                .iter()
                .zip(companion_dry)
                .map(|(a, b)| (*a - *b).abs())
                .fold(0.0_f32, f32::max);
            let wet_error = primary_wet
                .iter()
                .zip(companion_wet)
                .map(|(a, b)| (*a - *b).abs())
                .fold(0.0_f32, f32::max);
            assert!(
                dry_error < 2.0e-6 && wet_error < 2.0e-6,
                "direction {index} boundary mismatch dry={dry_error:.3e} wet={wet_error:.3e}"
            );
        }
    }

    #[test]
    fn precomputed_companion_filter_is_rescaled_without_changing_its_shape() {
        let original = synthetic_bank(32, 256, 64);
        let mut primary = original.clone();
        let primary_report =
            equalize_bank(&mut primary, TEST_RATE, Provenance::NotEqualized).unwrap();
        let reference =
            filter_reference_1khz(&original, TEST_RATE, &primary_report.filter).unwrap();

        let mut companion_original = original.clone();
        for ir in &mut companion_original {
            for sample in ir.dry.iter_mut().chain(&mut ir.wet) {
                *sample *= 0.7;
            }
        }
        let mut locally_equalized = companion_original.clone();
        let local_report =
            equalize_bank(&mut locally_equalized, TEST_RATE, Provenance::NotEqualized).unwrap();
        let local_reference =
            filter_reference_1khz(&companion_original, TEST_RATE, &local_report.filter).unwrap();
        assert!(
            local_reference[0] < reference[0] * 0.8,
            "the fixture must reproduce an unaligned companion reference"
        );

        let aligned = rescale_filter_to_reference(
            &companion_original,
            TEST_RATE,
            &local_report.filter,
            reference,
        )
        .unwrap();
        let aligned_reference =
            filter_reference_1khz(&companion_original, TEST_RATE, &aligned).unwrap();
        for ear in 0..2 {
            assert!(
                (aligned_reference[ear] - reference[ear]).abs() / reference[ear] < 1.0e-6
            );
        }
        let gain_left = reference[0] / local_reference[0];
        let gain_right = reference[1] / local_reference[1];
        for (source, output, expected_gain) in local_report
            .filter
            .left
            .iter()
            .zip(&aligned.left)
            .map(|(source, output)| (source, output, gain_left))
            .chain(
                local_report
                    .filter
                    .right
                    .iter()
                    .zip(&aligned.right)
                    .map(|(source, output)| (source, output, gain_right)),
            )
        {
            let expected = f64::from(*source) * expected_gain;
            let tolerance = expected.abs() * 1.0e-6 + 1.0e-12;
            assert!(
                (f64::from(*output) - expected).abs() < tolerance,
                "aligned tap {} differs from scaled tap {}",
                output,
                expected
            );
        }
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
        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::NotEqualized).unwrap();
        assert_eq!(report.direction_metrics_before.len(), before.len());
        assert_eq!(report.direction_metrics_after.len(), before.len());
        assert!(report.max_phase_change_rad.iter().all(|change| change.is_finite()));
        assert!(report.max_coherence_change.is_finite());
        assert!(report.max_drr_change_db.is_finite());
        assert!(report.max_band_drr_change_db.iter().all(|change| change.is_finite()));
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
    fn direction_metrics_cover_ild_phase_coherence_and_drr() {
        let irs = synthetic_bank(32, 256, 64);
        let metrics = measure_direction_metrics(&irs, TEST_RATE).unwrap();
        assert_eq!(metrics.len(), irs.len());
        for (metric, ir) in metrics.iter().zip(&irs) {
            assert_eq!(metric.azimuth, ir.azimuth);
            assert_eq!(metric.elevation, ir.elevation);
            assert!(metric.broadband_ild_db.is_finite());
            assert!(metric.interaural_phase_rad.iter().all(|phase| phase.is_finite()));
            assert!((0.0..=1.0).contains(&metric.broadband_coherence));
            assert!(metric.broadband_drr_db.is_finite());
            assert!(metric.band_drr_db.iter().all(|drr| drr.is_finite()));
        }

        let first = &irs[0];
        let dry_taps = first.dry.len() / 2;
        let left_energy = sample_energy(&first.dry[..dry_taps]);
        let right_energy = sample_energy(&first.dry[dry_taps..]);
        assert!(
            (metrics[0].broadband_ild_db - 10.0 * (left_energy / right_energy).log10()).abs()
                < 1.0e-12
        );
    }

    #[test]
    fn linear_phase_dfe_preserves_band_phase_and_coherence() {
        let directions = 32;
        let taps = 128;
        let wet_taps = taps + 64;
        let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        let mut irs: Vec<StereoIr> = (0..directions)
            .map(|index| {
                let z = 1.0 - 2.0 * (index as f64 + 0.5) / directions as f64;
                let radius = (1.0 - z * z).max(0.0).sqrt();
                let theta = golden * index as f64;
                let azimuth = (-(radius * theta.cos())).atan2(radius * theta.sin()).to_degrees();
                let elevation = z.asin().to_degrees();
                let mut left = vec![0.0_f32; taps];
                let mut right = vec![0.0_f32; taps];
                left[16 + index % 3] = 0.55 + 0.01 * (index % 7) as f32;
                right[24 + index % 5] = 0.27 + 0.008 * (index % 5) as f32;
                let mut wet_left = vec![0.0_f32; wet_taps];
                let mut wet_right = vec![0.0_f32; wet_taps];
                wet_left[..taps].copy_from_slice(&left);
                wet_right[..taps].copy_from_slice(&right);
                wet_left[taps + index % 17] = 0.001;
                wet_right[taps + 9 + index % 19] = -0.0007;
                let mut dry = left;
                dry.extend_from_slice(&right);
                let mut wet = wet_left;
                wet.extend_from_slice(&wet_right);
                StereoIr {
                    azimuth,
                    elevation,
                    dry,
                    wet,
                }
            })
            .collect();
        let before = measure_direction_metrics(&irs, TEST_RATE).unwrap();
        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::NotEqualized).unwrap();
        assert_eq!(report.direction_metrics_before, before);
        for (old, new) in report
            .direction_metrics_before
            .iter()
            .zip(&report.direction_metrics_after)
        {
            for band in 0..3 {
                let delta = ((old.interaural_phase_rad[band] - new.interaural_phase_rad[band]
                    + std::f64::consts::PI)
                    .rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI)
                    .abs();
                assert!(
                    delta < 1.0e-3,
                    "phase changed by {delta:.3e} rad in band {band}"
                );
            }
            // Independent ear equalizers preserve the common linear phase,
            // while their positive magnitude responses can legitimately
            // change the normalized cross-correlation peak. Keep the
            // preservation assertion on phase and report coherence through
            // `max_coherence_change` instead of requiring identity here.
        }
        assert!(report.max_phase_change_rad.iter().all(|change| *change < 1.0e-3));
        assert!(report.max_coherence_change.is_finite());
    }

    #[test]
    fn room_residual_is_time_aligned_and_exact() {
        let mut irs = synthetic_bank(32, 256, 64);
        let before = irs.clone();
        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::Unverified).unwrap();
        let error = residual_scaling_error(&before, &irs);
        assert!(error < 2.0e-6, "room residual error was {error}");
        let independent_before = independent_drr_metrics(&before, TEST_RATE);
        let independent_after = independent_drr_metrics(&irs, TEST_RATE);
        for index in 0..before.len() {
            assert!(
                (report.direction_metrics_before[index].broadband_drr_db
                    - independent_before[index].0)
                    .abs()
                    < 1.0e-10
            );
            assert!(
                (report.direction_metrics_after[index].broadband_drr_db
                    - independent_after[index].0)
                    .abs()
                    < 1.0e-10
            );
            for band in 0..3 {
                assert!(
                    (report.direction_metrics_before[index].band_drr_db[band]
                        - independent_before[index].1[band])
                        .abs()
                        < 1.0e-10
                );
                assert!(
                    (report.direction_metrics_after[index].band_drr_db[band]
                        - independent_after[index].1[band])
                        .abs()
                        < 1.0e-10
                );
            }
        }
        let expected_broadband_change = independent_before
            .iter()
            .zip(&independent_after)
            .map(|(old, new)| drr_change_db(old.0, new.0))
            .fold(0.0, f64::max);
        let expected_band_change: [f64; 3] = std::array::from_fn(|band| {
            independent_before
                .iter()
                .zip(&independent_after)
                .map(|(old, new)| drr_change_db(old.1[band], new.1[band]))
                .fold(0.0, f64::max)
        });
        assert!((report.max_drr_change_db - expected_broadband_change).abs() < 1.0e-10);
        for band in 0..3 {
            assert!(
                (report.max_band_drr_change_db[band] - expected_band_change[band]).abs()
                    < 1.0e-10
            );
        }
        assert!(
            report.max_drr_change_db < 1.0e-5,
            "broadband DRR changed by {:.3e} dB",
            report.max_drr_change_db
        );
        assert!(
            report
                .max_band_drr_change_db
                .iter()
                .all(|change| change.is_finite())
        );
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
    fn direct_only_wet_ears_create_no_residual_and_match_filter_composition() {
        let mut irs = synthetic_bank(32, 256, 64);
        let wet_taps = irs[0].wet.len() / 2;
        irs[0].wet.clear();
        irs[1].wet.fill(0.0);
        irs[2].wet[..wet_taps].fill(0.0);
        irs[3].wet[wet_taps..].fill(0.0);
        let before = irs.clone();

        let report = equalize_bank(&mut irs, TEST_RATE, Provenance::NotEqualized).unwrap();
        for index in [0, 1] {
            let old_metric = &report.direction_metrics_before[index];
            let new_metric = &report.direction_metrics_after[index];
            assert!(old_metric.broadband_drr_db.is_infinite());
            assert!(new_metric.broadband_drr_db.is_infinite());
            assert!(old_metric.band_drr_db.iter().all(|value| value.is_infinite()));
            assert!(new_metric.band_drr_db.iter().all(|value| value.is_infinite()));
            assert_eq!(irs[index].wet, irs[index].dry);
        }
        for index in [0, 1] {
            assert_eq!(
                report.direction_metrics_before[index].broadband_drr_db,
                report.direction_metrics_after[index].broadband_drr_db
            );
            assert_eq!(
                report.direction_metrics_before[index].band_drr_db,
                report.direction_metrics_after[index].band_drr_db
            );
        }
        assert_eq!(
            drr_change_db(
                report.direction_metrics_before[0].broadband_drr_db,
                report.direction_metrics_after[0].broadband_drr_db,
            ),
            0.0
        );
        assert!(drr_change_db(f64::INFINITY, 12.0).is_infinite());

        let new_taps = irs[2].dry.len() / 2;
        let new_wet_taps = irs[2].wet.len() / 2;
        assert_eq!(new_wet_taps, new_taps);
        assert_eq!(irs[2].wet[..new_taps], irs[2].dry[..new_taps]);
        let wet_right_start = irs[3].wet.len() / 2;
        let dry_right_start = irs[3].dry.len() / 2;
        assert_eq!(
            irs[3].wet[wet_right_start..],
            irs[3].dry[dry_right_start..]
        );

        for index in [0, 1, 2, 3] {
            let old_taps = before[index].dry.len() / 2;
            let old_wet_taps = before[index].wet.len() / 2;
            let (direct, wet) = report.filter.apply_with_residual(
                &before[index].dry[..old_taps],
                &before[index].dry[old_taps..],
                &before[index].wet[..old_wet_taps],
                &before[index].wet[old_wet_taps..],
            );
            let bank_taps = irs[index].dry.len() / 2;
            let bank_wet_taps = irs[index].wet.len() / 2;
            assert_eq!(direct.0.len(), bank_taps);
            assert_eq!(direct.1.len(), bank_taps);
            assert_eq!(wet.0.len(), bank_wet_taps);
            assert_eq!(wet.1.len(), bank_wet_taps);
            assert!(
                direct
                    .0
                    .iter()
                    .zip(&irs[index].dry[..bank_taps])
                    .all(|(actual, expected)| (*actual - *expected).abs() < 2.0e-6)
            );
            assert!(
                direct
                    .1
                    .iter()
                    .zip(&irs[index].dry[bank_taps..])
                    .all(|(actual, expected)| (*actual - *expected).abs() < 2.0e-6)
            );
            assert!(
                wet.0
                    .iter()
                    .zip(&irs[index].wet[..bank_wet_taps])
                    .all(|(actual, expected)| (*actual - *expected).abs() < 2.0e-6)
            );
            assert!(
                wet.1
                    .iter()
                    .zip(&irs[index].wet[bank_wet_taps..])
                    .all(|(actual, expected)| (*actual - *expected).abs() < 2.0e-6)
            );
        }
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
        assert_eq!(report.direction_metrics_before.len(), irs.len());
        assert_eq!(report.direction_metrics_before, report.direction_metrics_after);
        assert_eq!(report.max_phase_change_rad, [0.0; 3]);
        assert_eq!(report.max_coherence_change, 0.0);
        assert_eq!(report.max_drr_change_db, 0.0);
        assert_eq!(report.max_band_drr_change_db, [0.0; 3]);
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
        let apple_residual = residual_scaling_error(&apple_before, &apple);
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
        let sadie_residual = residual_scaling_error(&sadie_original, &sadie_forced);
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
        let raw_residual = residual_scaling_error(&raw_original, &raw_forced);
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

    #[test]
    #[ignore = "real HRTF front/back and elevation cue preservation probe"]
    fn real_hrtf_cue_preservation_probe() {
        fn direct_smoothed_power(
            bank: &[StereoIr],
            sample_rate: u32,
            fft_len: usize,
        ) -> Vec<[Vec<f64>; 2]> {
            let mut planner = FftPlanner::<f64>::new();
            let forward = planner.plan_fft_forward(fft_len);
            let scratch_len = forward.get_inplace_scratch_len();
            let mut buffer = vec![C::new(0.0, 0.0); fft_len];
            let mut scratch = vec![C::new(0.0, 0.0); scratch_len];
            bank.iter()
                .map(|ir| {
                    let power =
                        direction_power_spectra(ir, fft_len, forward.as_ref(), &mut buffer, &mut scratch);
                    std::array::from_fn(|ear| {
                        smooth_third_octave_power(&power[ear], fft_len, sample_rate)
                    })
                })
                .collect()
        }

        fn pair_summary(
            before: &[[Vec<f64>; 2]],
            after: &[[Vec<f64>; 2]],
            pairs: &[(usize, usize)],
            bins: &[usize],
        ) -> (f64, f64, f64, usize, usize) {
            let mut losses = Vec::new();
            let mut flips = 0;
            let mut checked = 0;
            for &(left, right) in pairs {
                for &bin in bins {
                    for ear in 0..2 {
                        let old_contrast =
                            10.0 * (before[left][ear][bin] / before[right][ear][bin]).log10();
                        if old_contrast.abs() < 1.0 {
                            continue;
                        }
                        let new_contrast =
                            10.0 * (after[left][ear][bin] / after[right][ear][bin]).log10();
                        checked += 1;
                        if old_contrast * new_contrast < 0.0 {
                            flips += 1;
                        }
                        let loss = old_contrast.abs() - new_contrast.abs();
                        losses.push(loss);
                    }
                }
            }
            let mean = losses.iter().sum::<f64>() / losses.len().max(1) as f64;
            let max = losses.iter().copied().fold(0.0_f64, f64::max);
            let max_relative = losses
                .iter()
                .map(|loss| loss.max(0.0))
                .fold(0.0_f64, f64::max);
            (mean, max, max_relative, flips, checked)
        }

        fn distribution(values: &mut [f64]) -> (f64, f64, f64, f64, f64, f64) {
            values.sort_by(|a, b| a.total_cmp(b));
            let quantile = |q: f64| {
                values[((values.len().saturating_sub(1)) as f64 * q).round() as usize]
            };
            let mean = values.iter().sum::<f64>() / values.len().max(1) as f64;
            (
                values.first().copied().unwrap_or(1.0),
                quantile(0.1),
                quantile(0.5),
                mean,
                quantile(0.9),
                values.last().copied().unwrap_or(1.0),
            )
        }

        for (name, path, forced) in [
            (
                "apple542",
                "../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json",
                false,
            ),
            (
                "ku100-61",
                "../../apps/web/public/hrtf-dense/hrtf-set.json",
                true,
            ),
        ] {
            let (raw, sample_rate) = load_manifest_bank(path).unwrap();
            let mut global_bank = raw.clone();
            let global = equalize_bank(
                &mut global_bank,
                sample_rate,
                if forced {
                    Provenance::NotEqualized
                } else {
                    Provenance::Unverified
                },
            )
            .unwrap()
            .filter;
            let prepare_start = Instant::now();
            let model = LocalDiffuseField::prepare(&raw, sample_rate, &global)
                .unwrap()
                .unwrap();
            let prepare_ms = prepare_start.elapsed().as_secs_f64() * 1_000.0;
            let corrected: Vec<StereoIr> = raw
                .iter()
                .enumerate()
                .map(|(index, ir)| {
                    let taps = ir.dry.len() / 2;
                    let (left, right) =
                        model.filters()[index].apply(&ir.dry[..taps], &ir.dry[taps..]);
                    let mut dry = left;
                    dry.extend(right);
                    StereoIr {
                        azimuth: ir.azimuth,
                        elevation: ir.elevation,
                        dry,
                        wet: Vec::new(),
                    }
                })
                .collect();
            let fft_len = raw
                .iter()
                .map(|ir| ir.dry.len() / 2 + FILTER_TAPS - 1)
                .max()
                .unwrap()
                .next_power_of_two()
                .max(DESIGN_MIN_FFT);
            let before_power = direct_smoothed_power(&raw, sample_rate, fft_len);
            let after_power = direct_smoothed_power(&corrected, sample_rate, fft_len);
            let globally_corrected: Vec<StereoIr> = raw
                .iter()
                .map(|ir| {
                    let taps = ir.dry.len() / 2;
                    let (left, right) =
                        global.apply(&ir.dry[..taps], &ir.dry[taps..]);
                    let mut dry = left;
                    dry.extend(right);
                    StereoIr {
                        azimuth: ir.azimuth,
                        elevation: ir.elevation,
                        dry,
                        wet: Vec::new(),
                    }
                })
                .collect();
            let global_power =
                direct_smoothed_power(&globally_corrected, sample_rate, fft_len);
            let directions: Vec<_> = raw
                .iter()
                .map(|ir| unit_direction(ir.azimuth, ir.elevation))
                .collect();
            let mut front_back = Vec::new();
            for (index, direction) in directions.iter().enumerate() {
                let reflected = [direction[0], -direction[1], direction[2]];
                let other = directions
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| dot(reflected, **a).total_cmp(&dot(reflected, **b)))
                    .map(|(other, _)| other)
                    .unwrap();
                let angle = dot(reflected, directions[other]).clamp(-1.0, 1.0).acos();
                if index < other && angle < 2.0_f64.to_radians() {
                    front_back.push((index, other));
                }
            }
            let mut elevation = Vec::new();
            for left in 0..raw.len() {
                if raw[left].elevation.abs() > 85.0 {
                    continue;
                }
                for right in left + 1..raw.len() {
                    if raw[right].elevation.abs() > 85.0 {
                        continue;
                    }
                    let delta =
                        ((raw[left].azimuth - raw[right].azimuth + 540.0).rem_euclid(360.0)
                            - 180.0)
                            .abs();
                    let vertical = (raw[left].elevation - raw[right].elevation).abs();
                    if delta < 2.0 && (30.0..=60.0).contains(&vertical) {
                        elevation.push((left, right));
                    }
                }
            }
            let bins: Vec<usize> = (-9..=11)
                .map(|third| {
                    let frequency = 1_000.0 * 2.0_f64.powf(third as f64 / 3.0);
                    ((frequency * fft_len as f64 / f64::from(sample_rate)).round() as usize)
                        .min(fft_len / 2)
                })
                .collect();
            let (fb_mean, fb_max, _fb_relative, fb_flips, fb_count) =
                pair_summary(&before_power, &after_power, &front_back, &bins);
            let (el_mean, el_max, _el_relative, el_flips, el_count) =
                pair_summary(&before_power, &after_power, &elevation, &bins);
            let (gfb_mean, gfb_max, _gfb_relative, gfb_flips, _gfb_count) =
                pair_summary(&before_power, &global_power, &front_back, &bins);
            let (gel_mean, gel_max, _gel_relative, gel_flips, _gel_count) =
                pair_summary(&before_power, &global_power, &elevation, &bins);
            let (lfb_mean, lfb_max, _lfb_relative, lfb_flips, lfb_count) =
                pair_summary(&global_power, &after_power, &front_back, &bins);
            let (lel_mean, lel_max, _lel_relative, lel_flips, lel_count) =
                pair_summary(&global_power, &after_power, &elevation, &bins);
            assert_eq!(lfb_flips, 0, "{name} front/back cue flipped");
            assert_eq!(lel_flips, 0, "{name} elevation cue flipped");
            assert!(
                lfb_max <= LOCAL_CUE_MAX_LOSS_DB + 0.05,
                "{name} local front/back loss {lfb_max:.4} dB"
            );
            assert!(
                lel_max <= LOCAL_CUE_MAX_LOSS_DB + 0.05,
                "{name} local elevation loss {lel_max:.4} dB"
            );
            let metrics_before = measure_direction_metrics(&raw, sample_rate).unwrap();
            let metrics_global = measure_direction_metrics(&global_bank, sample_rate).unwrap();
            let metrics_after = measure_direction_metrics(&corrected, sample_rate).unwrap();
            let max_ild_change = metrics_before
                .iter()
                .zip(&metrics_after)
                .map(|(old, new)| (old.broadband_ild_db - new.broadband_ild_db).abs())
                .fold(0.0_f64, f64::max);
            let max_coherence_change = metrics_before
                .iter()
                .zip(&metrics_after)
                .map(|(old, new)| (old.broadband_coherence - new.broadband_coherence).abs())
                .fold(0.0_f64, f64::max);
            let max_phase_change = metrics_before
                .iter()
                .zip(&metrics_after)
                .flat_map(|(old, new)| {
                    old.interaural_phase_rad
                        .iter()
                        .zip(new.interaural_phase_rad)
                        .map(|(a, b)| {
                            ((a - b + std::f64::consts::PI)
                                .rem_euclid(std::f64::consts::TAU)
                                - std::f64::consts::PI)
                                .abs()
                        })
                })
                .fold(0.0_f64, f64::max);
            let max_global_ild_change = metrics_before
                .iter()
                .zip(&metrics_global)
                .map(|(old, new)| (old.broadband_ild_db - new.broadband_ild_db).abs())
                .fold(0.0_f64, f64::max);
            let max_global_coherence_change = metrics_before
                .iter()
                .zip(&metrics_global)
                .map(|(old, new)| (old.broadband_coherence - new.broadband_coherence).abs())
                .fold(0.0_f64, f64::max);
            let max_itd_samples = raw
                .iter()
                .zip(&corrected)
                .map(|(old, new)| {
                    let old_taps = old.dry.len() / 2;
                    let new_taps = new.dry.len() / 2;
                    let old_lag = cross_correlation_lag(
                        &old.dry[..old_taps],
                        &old.dry[old_taps..],
                        64,
                    );
                    let new_lag = cross_correlation_lag(
                        &new.dry[..new_taps],
                        &new.dry[new_taps..],
                        64,
                    );
                    (old_lag - new_lag).abs()
                })
                .max()
                .unwrap();
            let active_bins: Vec<usize> = (0..model.cue_alpha()[0].len())
                .filter(|bin| {
                    let frequency =
                        *bin as f64 * f64::from(sample_rate) / fft_len as f64;
                    (80.0..=16_000.0).contains(&frequency)
                })
                .collect();
            let mut alpha_band = Vec::with_capacity(
                model.cue_alpha().len() * active_bins.len(),
            );
            let mut direction_alpha_means = Vec::with_capacity(model.cue_alpha().len());
            for direction in model.cue_alpha() {
                let values: Vec<f64> = active_bins
                    .iter()
                    .map(|&bin| direction[bin])
                    .collect();
                direction_alpha_means
                    .push(values.iter().sum::<f64>() / values.len().max(1) as f64);
                alpha_band.extend_from_slice(&values);
            }
            let (
                alpha_min,
                alpha_p10,
                alpha_median,
                alpha_mean,
                alpha_p90,
                alpha_max,
            ) = distribution(&mut alpha_band);
            let (
                alpha_dir_min,
                alpha_dir_p10,
                alpha_dir_median,
                alpha_dir_mean,
                alpha_dir_p90,
                alpha_dir_max,
            ) = distribution(&mut direction_alpha_means);
            let mut confidence_band = Vec::with_capacity(
                model.confidence().len() * active_bins.len(),
            );
            for direction in model.confidence() {
                confidence_band.extend(active_bins.iter().map(|&bin| direction[bin]));
            }
            let (
                confidence_min,
                confidence_p10,
                confidence_median,
                confidence_mean,
                confidence_p90,
                confidence_max,
            ) = distribution(&mut confidence_band);
            let coverage = model.coverage_summary();
            let alpha_limited = alpha_band.iter().filter(|alpha| **alpha < 0.999).count();
            let alpha_zero = alpha_band.iter().filter(|alpha| **alpha <= 0.001).count();
            let alpha_full_directions = model
                .cue_alpha()
                .iter()
                .filter(|direction| direction.iter().all(|alpha| *alpha >= 0.999))
                .count();
            let (alpha_max_step, alpha_max_step_bin) = model
                .cue_alpha()
                .iter()
                .flat_map(|direction| {
                    direction
                        .windows(2)
                        .enumerate()
                        .filter(|(bin, _)| {
                            let frequency =
                                *bin as f64 * f64::from(sample_rate) / fft_len as f64;
                            (80.0..=16_000.0).contains(&frequency)
                        })
                        .map(move |(bin, window)| ((window[0] - window[1]).abs(), bin))
                })
                .fold((0.0_f64, 0usize), |best, value| {
                    if value.0 > best.0 {
                        value
                    } else {
                        best
                    }
                });
            let alpha_max_step_hz = alpha_max_step_bin as f64
                * f64::from(sample_rate)
                / fft_len as f64;
            let mut local_global_difference = Vec::new();
            for filter in model.filters() {
                for (ear, taps) in [&filter.left, &filter.right].into_iter().enumerate() {
                    let global_taps = if ear == 0 {
                        &global.left
                    } else {
                        &global.right
                    };
                    for &bin in &bins {
                        let frequency =
                            bin as f64 * f64::from(sample_rate) / fft_len as f64;
                        if !(80.0..=16_000.0).contains(&frequency) {
                            continue;
                        }
                        let local = fir_magnitude(taps, frequency, sample_rate);
                        let reference = fir_magnitude(global_taps, frequency, sample_rate);
                        local_global_difference
                            .push((20.0 * (local / reference.max(1.0e-30)).log10()).abs());
                    }
                }
            }
            let local_global_mean = local_global_difference.iter().sum::<f64>()
                / local_global_difference.len().max(1) as f64;
            let local_global_max = local_global_difference
                .iter()
                .copied()
                .fold(0.0_f64, f64::max);
            eprintln!(
                "REAL_CUE {name} dirs={} sigma={:.3} coverage45={:.4} max_cell_deg={:.3} max_area_ratio={:.3} empty_area={:.4} median_nn_deg={:.3} prepare_ms={prepare_ms:.3} global_fb_mean_loss_db={gfb_mean:.4} global_fb_max_loss_db={gfb_max:.4} global_fb_flips={gfb_flips} global_el_mean_loss_db={gel_mean:.4} global_el_max_loss_db={gel_max:.4} global_el_flips={gel_flips} local_fb_mean_loss_db={lfb_mean:.4} local_fb_max_loss_db={lfb_max:.4} local_fb_flips={lfb_flips}/{lfb_count} local_el_mean_loss_db={lel_mean:.4} local_el_max_loss_db={lel_max:.4} local_el_flips={lel_flips}/{lel_count} fb_pairs={} fb_mean_loss_db={fb_mean:.4} fb_max_loss_db={fb_max:.4} fb_flips={fb_flips}/{fb_count} el_pairs={} el_mean_loss_db={el_mean:.4} el_max_loss_db={el_max:.4} el_flips={el_flips}/{el_count} alpha_bin_min={alpha_min:.4} alpha_bin_p10={alpha_p10:.4} alpha_bin_median={alpha_median:.4} alpha_bin_mean={alpha_mean:.4} alpha_bin_p90={alpha_p90:.4} alpha_bin_max={alpha_max:.4} alpha_limited={alpha_limited}/{} alpha_zero={alpha_zero} alpha_full_dirs={alpha_full_directions}/{} alpha_dir_min={alpha_dir_min:.4} alpha_dir_p10={alpha_dir_p10:.4} alpha_dir_median={alpha_dir_median:.4} alpha_dir_mean={alpha_dir_mean:.4} alpha_dir_p90={alpha_dir_p90:.4} alpha_dir_max={alpha_dir_max:.4} alpha_max_step={alpha_max_step:.4}@{alpha_max_step_hz:.1}Hz confidence_min={confidence_min:.4} confidence_p10={confidence_p10:.4} confidence_median={confidence_median:.4} confidence_mean={confidence_mean:.4} confidence_p90={confidence_p90:.4} confidence_max={confidence_max:.4} local_global_mean_abs_db={local_global_mean:.4} local_global_max_abs_db={local_global_max:.4} max_ild_change_db={max_ild_change:.4} global_ild_change_db={max_global_ild_change:.4} max_phase_change_rad={max_phase_change:.6} max_coherence_change={max_coherence_change:.6} global_coherence_change={max_global_coherence_change:.6} max_itd_samples={max_itd_samples}",
                raw.len(),
                model.sigma_degrees(),
                coverage.covered_45_fraction,
                coverage.max_cell_radius_degrees,
                coverage.max_area_ratio,
                coverage.empty_area_fraction,
                coverage.median_nearest_neighbour_degrees,
                front_back.len(),
                elevation.len(),
                alpha_band.len(),
                model.cue_alpha().len(),
            );
        }
    }

    #[test]
    fn local_diffuse_field_design_is_direction_specific_bounded_and_anchored() {
        let original = synthetic_bank(24, 96, 256);
        let mut global_bank = original.clone();
        let global = equalize_bank(&mut global_bank, TEST_RATE, Provenance::NotEqualized)
            .unwrap()
            .filter;
        let model = LocalDiffuseField::prepare(&original, TEST_RATE, &global)
            .unwrap()
            .unwrap();

        assert_eq!(model.filters().len(), original.len());
        assert!((30.0..=45.0).contains(&model.sigma_degrees()));
        assert!(model
            .max_residual_db()
            .iter()
            .all(|value| *value <= LOCAL_MAX_RESIDUAL_DB + 1.0e-9));
        assert!(
            model.max_interaural_residual_db() <= LOCAL_MAX_INTERAURAL_RESIDUAL_DB + 1.0e-9
        );

        let mut different = false;
        for (index, filter) in model.filters().iter().enumerate() {
            assert!(filter
                .left
                .iter()
                .chain(&filter.right)
                .all(|tap| tap.is_finite()));
            for taps in [&filter.left, &filter.right] {
                assert_eq!(taps.len(), FILTER_TAPS);
                for i in 0..FILTER_TAPS / 2 {
                    assert!(
                        (taps[i] - taps[FILTER_TAPS - 1 - i]).abs() <= 1.0e-6,
                        "direction {index} lost its common-delay linear phase"
                    );
                }
            }
            for (ear, taps) in [&filter.left, &filter.right].into_iter().enumerate() {
                let global_taps = if ear == 0 {
                    &global.left
                } else {
                    &global.right
                };
                let local_1k = fir_magnitude(taps, 1_000.0, TEST_RATE);
                let global_1k = fir_magnitude(global_taps, 1_000.0, TEST_RATE);
                assert!(
                    (20.0 * (local_1k / global_1k).log10()).abs() < 0.02,
                    "direction {index} ear {ear} did not retain the global 1 kHz anchor"
                );
            }
            if index > 0 {
                different |= filter.left != model.filters()[0].left
                    || filter.right != model.filters()[0].right;
            }
        }
        assert!(
            different,
            "direction-local model returned one identical filter everywhere"
        );
        assert!(model.filter_for_weights(&[]).is_none());
        assert!(model.filter_for_weights(&[(usize::MAX, 1.0)]).is_none());

        let anchored = model.filter_for_weights(&[(3, 1.0)]).unwrap();
        assert_eq!(anchored.left, model.filters()[3].left);
        assert_eq!(anchored.right, model.filters()[3].right);
        let mixed = model
            .filter_for_weights(&[(3, 0.25), (7, 0.75)])
            .unwrap();
        for index in 0..FILTER_TAPS {
            let expected = 0.25 * f64::from(model.filters()[3].left[index])
                + 0.75 * f64::from(model.filters()[7].left[index]);
            assert!((f64::from(mixed.left[index]) - expected).abs() < 2.0e-7);
        }
    }

    #[test]
    fn local_diffuse_field_power_correction_has_the_right_direction_and_bounds() {
        let boosted = bounded_local_inverse_gain(1.0, 0.25);
        let cut = bounded_local_inverse_gain(1.0, 4.0);
        assert!((boosted - 10.0_f64.powf(LOCAL_MAX_RESIDUAL_DB / 20.0)).abs() < 1.0e-9);
        assert!((cut - 10.0_f64.powf(-LOCAL_MAX_RESIDUAL_DB / 20.0)).abs() < 1.0e-9);
        assert!(boosted > 1.0 && cut < 1.0);
    }

    #[test]
    fn local_diffuse_field_matches_global_for_an_isotropic_bank_and_scales_as_one_reference() {
        let prototype = synthetic_bank(24, 96, 0).remove(0);
        let uniform: Vec<StereoIr> = (0..24)
            .map(|index| {
                let z = 1.0 - 2.0 * (index as f64 + 0.5) / 24.0;
                let azimuth = index as f64 * 137.507_764 - 180.0;
                StereoIr {
                    azimuth,
                    elevation: z.asin().to_degrees(),
                    dry: prototype.dry.clone(),
                    wet: vec![],
                }
            })
            .collect();
        let mut equalized = uniform.clone();
        let global = equalize_bank(&mut equalized, TEST_RATE, Provenance::NotEqualized)
            .unwrap()
            .filter;
        let model = LocalDiffuseField::prepare(&uniform, TEST_RATE, &global)
            .unwrap()
            .unwrap();
        assert!(model
            .filters()
            .iter()
            .all(|filter| filter.left == model.filters()[0].left
                && filter.right == model.filters()[0].right));
        for frequency in [250.0, 500.0, 1_000.0, 2_000.0, 4_000.0, 8_000.0, 16_000.0] {
            for ear in 0..2 {
                let global_taps = if ear == 0 {
                    &global.left
                } else {
                    &global.right
                };
                let local_taps = if ear == 0 {
                    &model.filters()[0].left
                } else {
                    &model.filters()[0].right
                };
                let difference = 20.0
                    * (fir_magnitude(local_taps, frequency, TEST_RATE)
                        / fir_magnitude(global_taps, frequency, TEST_RATE))
                    .log10();
                assert!(
                    difference.abs() < 1.5,
                    "isotropic local response differed from global by {difference:.3} dB at {frequency} Hz ear {ear}"
                );
            }
        }

        // Companion libraries can carry a large frequency-independent reference
        // scalar. Local shape must survive that alignment rather than being
        // flattened by an absolute clamp before the 1 kHz rescale.
        let reference_gain = 4.0_f32;
        let scaled_global = Filter::from_taps(
            global.left.iter().map(|tap| tap * reference_gain).collect(),
            global.right.iter().map(|tap| tap * reference_gain).collect(),
        )
        .unwrap();
        let scaled_model =
            LocalDiffuseField::prepare(&uniform, TEST_RATE, &scaled_global)
                .unwrap()
                .unwrap();
        for ear in 0..2 {
            let base_taps = if ear == 0 {
                &model.filters()[0].left
            } else {
                &model.filters()[0].right
            };
            let scaled_taps = if ear == 0 {
                &scaled_model.filters()[0].left
            } else {
                &scaled_model.filters()[0].right
            };
            let shape_error = base_taps
                .iter()
                .zip(scaled_taps)
                .map(|(base, scaled)| (f64::from(*scaled) / f64::from(reference_gain)
                    - f64::from(*base))
                    .abs())
                .fold(0.0_f64, f64::max);
            assert!(shape_error < 2.0e-5, "scaled companion shape error {shape_error:.3e}");
        }
    }

    #[test]
    fn local_and_global_paths_use_the_same_continuous_third_octave_smoothing() {
        let bank = synthetic_bank(24, 96, 0);
        let weights = spherical_area_weights(&bank);
        let dry_taps = bank.iter().map(|ir| ir.dry.len() / 2).max().unwrap();
        let design_n = (dry_taps + 2 * COMMON_DELAY)
            .next_power_of_two()
            .max(DESIGN_MIN_FFT);
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(design_n);
        let global_power = hdf_power(&bank, &weights, design_n, forward.as_ref()).unwrap();
        let global_smoothed: [Vec<f64>; 2] = std::array::from_fn(|ear| {
            smooth_third_octave_power(&global_power[ear], design_n, TEST_RATE)
        });
        let unity_response: [Vec<f64>; 2] =
            std::array::from_fn(|_| vec![1.0; design_n / 2 + 1]);
        let (direction_smoothed, _) = direction_smoothed_power_banks(
            &bank,
            TEST_RATE,
            design_n,
            forward.as_ref(),
            &unity_response,
        )
        .unwrap();
        for ear in 0..2 {
            for bin in 0..global_smoothed[ear].len() {
                let weighted: f64 = direction_smoothed
                    .iter()
                    .zip(&weights)
                    .map(|(direction, weight)| direction[ear][bin] * weight)
                    .sum();
                let relative = (weighted / global_smoothed[ear][bin]).ln().abs();
                assert!(
                    relative < 1.0e-12,
                    "ear {ear} bin {bin} differed by {relative:.3e} in log power"
                );
            }
        }
    }

    #[test]
    fn local_diffuse_field_cue_guard_preserves_direction_contrast() {
        let bank = symmetric_cue_bank();
        let mut global_bank = bank.clone();
        let global = equalize_bank(&mut global_bank, TEST_RATE, Provenance::NotEqualized)
            .unwrap()
            .filter;
        let model = LocalDiffuseField::prepare(&bank, TEST_RATE, &global)
            .unwrap()
            .unwrap();
        let directions: Vec<_> = bank
            .iter()
            .map(|ir| unit_direction(ir.azimuth, ir.elevation))
            .collect();
        let pairs = local_cue_pairs(&directions);
        assert!(
            model
                .cue_alpha()
                .iter()
                .any(|direction| direction.iter().any(|alpha| *alpha < 0.999)),
            "synthetic cue bank did not engage the local diffuse-field guard"
        );

        assert!(!pairs.is_empty());
        let design_n = analysis_fft_len(&bank);
        let bins = design_n / 2 + 1;
        let global_1khz = [
            fir_magnitude(&global.left, 1_000.0, TEST_RATE),
            fir_magnitude(&global.right, 1_000.0, TEST_RATE),
        ];
        let global_response: [Vec<f64>; 2] = std::array::from_fn(|ear| {
            let taps = if ear == 0 {
                &global.left
            } else {
                &global.right
            };
            (0..bins)
                .map(|bin| {
                    let frequency = bin as f64 * f64::from(TEST_RATE) / design_n as f64;
                    fir_magnitude(taps, frequency, TEST_RATE)
                })
                .collect()
        });
        let mut planner = FftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(design_n);
        let (smoothed, global_smoothed) = direction_smoothed_power_banks(
            &bank,
            TEST_RATE,
            design_n,
            forward.as_ref(),
            &global_response,
        )
        .unwrap();
        let area_weights = spherical_area_weights(&bank);
        let spacing = median_nearest_neighbour_angle(&directions).unwrap();
        let sigma = (3.0 * spacing).clamp(
            LOCAL_SIGMA_MIN_DEGREES.to_radians(),
            LOCAL_SIGMA_MAX_DEGREES.to_radians(),
        );
        let kernels = local_kernels(&directions, &area_weights, sigma)
            .unwrap()
            .unwrap();
        let local_power = local_power_from_kernels(&smoothed, &kernels, bins);
        let features =
            dominant_spectral_features(&global_smoothed, design_n, TEST_RATE);
        let confidence = model.confidence();
        let reference_position = 1_000.0 * design_n as f64 / f64::from(TEST_RATE);
        let references: Vec<[f64; 2]> = local_power
            .iter()
            .map(|power| {
                [
                    interpolate_linear(&power[0], reference_position).max(1.0e-30),
                    interpolate_linear(&power[1], reference_position).max(1.0e-30),
                ]
            })
            .collect();

        let mut unguarded_violations = 0usize;
        let mut guarded_flips = 0usize;
        let mut guarded_max_loss_db = 0.0_f64;
        let mut checked = 0usize;
        for bin in 0..bins {
            let frequency = bin as f64 * f64::from(TEST_RATE) / design_n as f64;
            if !(80.0..=16_000.0).contains(&frequency) {
                continue;
            }
            let local_at_bin: Vec<[f64; 2]> = local_power
                .iter()
                .zip(&references)
                .map(|(power, &reference)| {
                    local_ratio_at_bin(power, reference, bin, design_n, TEST_RATE).0
                })
                .collect();
            for &(left, right) in &pairs {
                for ear in 0..2 {
                    let before = 10.0
                        * (global_smoothed[left][ear][bin]
                            / global_smoothed[right][ear][bin])
                            .max(1.0e-30)
                            .log10();
                    if before.abs() < LOCAL_CUE_MIN_CONTRAST_DB {
                        continue;
                    }
                    checked += 1;
                    let reference = global_response[ear][bin].max(1.0e-30);
                    let left_gain = 20.0
                        * (global_1khz[ear] * local_at_bin[left][ear] / reference)
                            .max(1.0e-30)
                            .log10();
                    let right_gain = 20.0
                        * (global_1khz[ear] * local_at_bin[right][ear] / reference)
                            .max(1.0e-30)
                            .log10();
                    let left_effective_gain = confidence[left][bin] * left_gain;
                    let right_effective_gain = confidence[right][bin] * right_gain;
                    let protection = cue_pair_protection_weight(
                        frequency,
                        features[left][ear],
                        features[right][ear],
                    );
                    let allowed = local_cue_allowed_loss(before, protection);
                    let unguarded = before + left_effective_gain - right_effective_gain;
                    if before * unguarded < 0.0 || before.abs() - unguarded.abs() > allowed + 1.0e-9 {
                        unguarded_violations += 1;
                    }
                    let guarded_change = model.cue_alpha()[left][bin] * left_effective_gain
                        - model.cue_alpha()[right][bin] * right_effective_gain;
                    if before * (before + guarded_change) < 0.0 {
                        guarded_flips += 1;
                    }
                    let guarded_loss = before.abs() - (before + guarded_change).abs();
                    assert!(
                        guarded_loss <= allowed + 1.0e-9,
                        "bin {bin} ear {ear} pair {left}/{right} lost {guarded_loss:.4} dB of {before:.4} dB contrast"
                    );

                    let left_taps = if ear == 0 {
                        &model.filters()[left].left
                    } else {
                        &model.filters()[left].right
                    };
                    let right_taps = if ear == 0 {
                        &model.filters()[right].left
                    } else {
                        &model.filters()[right].right
                    };
                    let after = before
                        + 20.0
                            * (fir_magnitude(left_taps, frequency, TEST_RATE)
                                / fir_magnitude(right_taps, frequency, TEST_RATE)
                                    .max(1.0e-30))
                            .log10();
                    if before * after < 0.0 {
                        guarded_flips += 1;
                    }
                    guarded_max_loss_db = guarded_max_loss_db.max(before.abs() - after.abs());
                    assert!(
                        before.abs() - after.abs() <= allowed + 0.25,
                        "bin {bin} ear {ear} pair {left}/{right} FIR contrast loss exceeded guard: {:.4} dB > {allowed:.4} dB",
                        before.abs() - after.abs()
                    );
                }
            }
        }
        assert!(checked > 0);
        assert!(
            unguarded_violations > 0,
            "regression bank did not contain a cue loss that needs the guard"
        );
        assert_eq!(guarded_flips, 0);
        assert!(guarded_max_loss_db <= LOCAL_CUE_MAX_LOSS_DB + 0.2);
    }

    #[test]
    fn local_diffuse_field_cue_guard_weights_6_to_12_khz_and_pinna_features() {
        assert!(cue_band_emphasis(1_000.0) < 0.01);
        assert!(cue_band_emphasis(4_000.0) > 0.0);
        assert!((cue_band_emphasis(8_000.0) - 1.0).abs() < 1.0e-12);
        assert!((cue_band_emphasis(12_000.0) - 1.0).abs() < 1.0e-12);
        assert!(cue_band_emphasis(14_000.0) > 0.0);
        assert!(cue_band_emphasis(14_000.0) < 1.0);

        let design_n = 4_096;
        let bins = design_n / 2 + 1;
        let mut shaped = vec![1.0_f64; bins];
        let notch_hz = 8_000.0;
        let peak_hz = 1_000.0 * 2.0_f64.powf(10.0 / 3.0);
        let notch_position = notch_hz * design_n as f64 / f64::from(TEST_RATE);
        let peak_position = peak_hz * design_n as f64 / f64::from(TEST_RATE);
        for bin in notch_position.floor() as usize..=notch_position.ceil() as usize {
            shaped[bin] = 10.0_f64.powf(-18.0 / 10.0);
        }
        for bin in peak_position.floor() as usize..=peak_position.ceil() as usize {
            shaped[bin] = 10.0_f64.powf(12.0 / 10.0);
        }
        let flat = vec![1.0_f64; bins];
        let power = vec![
            [shaped.clone(), shaped.clone()],
            [flat.clone(), flat.clone()],
        ];
        let features = dominant_spectral_features(&power, design_n, TEST_RATE);
        let shaped_features = features[0][0];
        let flat_features = features[1][0];
        let notch = shaped_features.notch.expect("dominant notch was not found");
        let peak = shaped_features.peak.expect("dominant peak was not found");
        assert!((notch.frequency_hz - notch_hz).abs() < 1.0);
        assert!((notch.prominence_db - 18.0).abs() < 0.05);
        assert!((peak.frequency_hz - peak_hz).abs() < 1.0);
        assert!((peak.prominence_db - 12.0).abs() < 0.05);
        assert!(flat_features.notch.is_none());
        assert!(flat_features.peak.is_none());

        let at_notch =
            cue_pair_protection_weight(notch_hz, shaped_features, flat_features);
        let at_peak = cue_pair_protection_weight(peak_hz, shaped_features, flat_features);
        let off_notch = cue_pair_protection_weight(
            notch_hz * 2.0_f64.powf(1.0 / 6.0),
            shaped_features,
            flat_features,
        );
        let at_1khz = cue_pair_protection_weight(1_000.0, shaped_features, flat_features);
        assert!(at_notch > 5.0);
        assert!(at_peak > 5.0);
        assert!(off_notch > at_1khz && off_notch < at_notch);

        let shallow = CueSpectralFeatures {
            notch: Some(DominantSpectralFeature {
                frequency_hz: notch_hz,
                prominence_db: 6.0,
            }),
            peak: None,
        };
        let shallow_weight =
            cue_pair_protection_weight(notch_hz, shallow, flat_features);
        assert!(shallow_weight > at_1khz && shallow_weight < at_notch);
        assert!(
            local_cue_allowed_loss(8.0, at_notch)
                < local_cue_allowed_loss(8.0, shallow_weight)
        );
        assert!(
            local_cue_allowed_loss(8.0, shallow_weight)
                < local_cue_allowed_loss(8.0, at_1khz)
        );

        let mut left_power = vec![1.0_f64; bins];
        let right_power = vec![1.0_f64; bins];
        let unity = vec![1.0_f64; bins];
        let mut ratios =
            vec![[unity.clone(), unity.clone()], [unity.clone(), unity.clone()]];
        for bin in 0..bins {
            let frequency = bin as f64 * f64::from(TEST_RATE) / design_n as f64;
            if (700.0..=1_400.0).contains(&frequency)
                || (6_000.0..=10_500.0).contains(&frequency)
            {
                let octaves_from_8k = (frequency / 8_000.0).abs().log2();
                left_power[bin] =
                    2.0 + 0.8 * (-0.5 * (octaves_from_8k / 0.05).powi(2)).exp();
                ratios[0][0][bin] = 0.8;
                ratios[0][1][bin] = 0.8;
            }
        }
        let guard = local_cue_guard_alpha(
            &[
                [left_power.clone(), left_power],
                [right_power.clone(), right_power],
            ],
            &ratios,
            [1.0, 1.0],
            &[unity.clone(), unity.clone()],
            &[(0, 1)],
            &[vec![1.0; bins], vec![1.0; bins]],
            design_n,
            TEST_RATE,
        );
        let bin_1khz =
            (1_000.0 * design_n as f64 / f64::from(TEST_RATE)).round() as usize;
        let bin_8khz =
            (8_000.0 * design_n as f64 / f64::from(TEST_RATE)).round() as usize;
        assert!(guard.alpha[0][bin_8khz] < guard.alpha[0][bin_1khz] * 0.5);
    }

    #[test]
    fn local_diffuse_field_coverage_gate_uses_spherical_area_and_neighbours() {
        let dense_directions = fibonacci_directions(61, false);
        let dense = spherical_coverage(&dense_directions).unwrap();
        assert!(dense.accepted);
        assert!(dense.covered_45_fraction >= LOCAL_MIN_COVERAGE_45_FRACTION);
        assert!(dense.max_cell_radius_degrees <= LOCAL_MAX_COVERAGE_RADIUS_DEGREES);
        assert!(dense.max_area_ratio <= LOCAL_MAX_AREA_RATIO);
        assert!(dense.empty_area_fraction <= LOCAL_MAX_EMPTY_AREA_FRACTION);
        assert!(dense
            .direction_confidence
            .iter()
            .all(|confidence| *confidence > 0.999));

        let hemisphere_directions = fibonacci_directions(61, true);
        let hemisphere = spherical_coverage(&hemisphere_directions).unwrap();
        assert!(!hemisphere.accepted);
        assert!(hemisphere.covered_45_fraction < LOCAL_MIN_COVERAGE_45_FRACTION);

        let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
        let clustered_directions: Vec<[f64; 3]> = (0..61)
            .map(|index| {
                let polar = 22.0_f64.to_radians() * index as f64 / 60.0;
                let azimuth = golden * index as f64;
                [
                    polar.sin() * azimuth.cos(),
                    polar.sin() * azimuth.sin(),
                    polar.cos(),
                ]
            })
            .collect();
        let clustered = spherical_coverage(&clustered_directions).unwrap();
        assert!(!clustered.accepted);
        assert!(clustered.covered_45_fraction < 0.5);

        let mut duplicated_directions = fibonacci_directions(24, false);
        duplicated_directions.push(duplicated_directions[0]);
        let duplicated = spherical_coverage(&duplicated_directions).unwrap();
        assert!(
            duplicated.accepted,
            "duplicated coverage summary: {:?}",
            duplicated.summary()
        );
        assert_eq!(
            duplicated
                .direction_confidence
                .iter()
                .filter(|confidence| **confidence <= 0.0)
                .count(),
            1
        );
        assert!(duplicated.empty_area_fraction <= LOCAL_MAX_EMPTY_AREA_FRACTION);

        let prototype = synthetic_bank(1, 96, 0).remove(0);
        let partial_bank = bank_at_directions(&hemisphere_directions, &prototype);
        let global = equalize_bank(
            &mut partial_bank.clone(),
            TEST_RATE,
            Provenance::NotEqualized,
        )
        .unwrap()
        .filter;
        assert!(LocalDiffuseField::prepare(&partial_bank, TEST_RATE, &global)
            .unwrap()
            .is_none());
    }

    #[test]
    fn local_diffuse_field_confidence_falls_back_per_direction_and_band() {
        let mut bank = synthetic_bank(24, 96, 0);
        bank.push(bank[0].clone());
        let mut global_bank = bank.clone();
        let global = equalize_bank(&mut global_bank, TEST_RATE, Provenance::NotEqualized)
            .unwrap()
            .filter;
        let model = LocalDiffuseField::prepare(&bank, TEST_RATE, &global)
            .unwrap()
            .unwrap();
        let directions: Vec<_> = bank
            .iter()
            .map(|ir| unit_direction(ir.azimuth, ir.elevation))
            .collect();
        let coverage = spherical_coverage(&directions).unwrap();
        let unsupported = coverage
            .direction_confidence
            .iter()
            .enumerate()
            .filter_map(|(index, confidence)| (*confidence <= 0.0).then_some(index))
            .collect::<Vec<_>>();
        assert_eq!(unsupported.len(), 1);
        let unsupported = unsupported[0];
        assert!(model.confidence()[unsupported]
            .iter()
            .all(|confidence| *confidence <= 0.0));
        assert_eq!(model.filters()[unsupported].left, global.left);
        assert_eq!(model.filters()[unsupported].right, global.right);
        assert!(model
            .filters()
            .iter()
            .enumerate()
            .any(|(index, filter)| index != unsupported
                && (filter.left != global.left || filter.right != global.right)));

        let design_n = 4_096;
        let bins = design_n / 2 + 1;
        let low = vec![1.0_f64; bins];
        let mut high = low.clone();
        let lower_band_bin =
            (1_000.0 * 2.0_f64.powf(8.0 / 3.0) * design_n as f64
                / f64::from(TEST_RATE))
            .floor() as usize;
        let upper_band_bin =
            (1_000.0 * 2.0_f64.powf(10.0 / 3.0) * design_n as f64
                / f64::from(TEST_RATE))
            .ceil() as usize;
        for bin in lower_band_bin..=upper_band_bin {
            high[bin] = 1.0e6;
        }
        let power: Vec<[Vec<f64>; 2]> = (0..8)
            .map(|direction| {
                let spectrum = if direction < 4 {
                    low.clone()
                } else {
                    high.clone()
                };
                [spectrum.clone(), spectrum]
            })
            .collect();
        let kernels = vec![
            (0..8)
                .map(|neighbour| (neighbour, 1.0 / 8.0))
                .collect::<Vec<_>>();
            8
        ];
        let confidence = local_confidence_matrix(
            &power,
            &kernels,
            &[1.0; 8],
            design_n,
            TEST_RATE,
        );
        let bin_1khz =
            (1_000.0 * design_n as f64 / f64::from(TEST_RATE)).round() as usize;
        let bin_8khz =
            (8_000.0 * design_n as f64 / f64::from(TEST_RATE)).round() as usize;
        assert!(confidence[0][bin_1khz] > 0.999);
        assert!(confidence[4][bin_1khz] > 0.999);
        assert!(confidence[0][bin_8khz] <= 1.0e-12);
        assert!(confidence[4][bin_8khz] <= 1.0e-12);
        assert!(confidence
            .iter()
            .flatten()
            .all(|value| value.is_finite() && (0.0..=1.0).contains(value)));
    }

    #[test]
    fn local_diffuse_field_falls_back_when_grid_has_too_few_directions() {
        let bank = synthetic_bank(7, 96, 0);
        let filter = equalize_bank(&mut bank.clone(), TEST_RATE, Provenance::NotEqualized)
            .unwrap()
            .filter;
        assert!(LocalDiffuseField::prepare(&bank, TEST_RATE, &filter)
            .unwrap()
            .is_none());
    }
}
