//! Test-only fixed spectral preparation for a mono-derived short decorrelator.
//! Uses HRTF/extent coefficients, never song levels. Runtime remains the same
//! two private convolvers plus the 23/71-sample allpass cascade.
use super::*;

const SHORT: [usize; 2] = [23, 71];

#[derive(Clone, Copy)]
struct Recipe {
    name: &'static str,
    erb_radius: f64,
    cap_db: f64,
}

const RECIPES: [Recipe; 8] = [
    Recipe {
        name: "erb025-cap3",
        erb_radius: 0.25,
        cap_db: 3.0,
    },
    Recipe {
        name: "erb025-cap6",
        erb_radius: 0.25,
        cap_db: 6.0,
    },
    Recipe {
        name: "erb050-cap3",
        erb_radius: 0.5,
        cap_db: 3.0,
    },
    Recipe {
        name: "erb050-cap6",
        erb_radius: 0.5,
        cap_db: 6.0,
    },
    Recipe {
        name: "erb100-cap3",
        erb_radius: 1.0,
        cap_db: 3.0,
    },
    Recipe {
        name: "erb100-cap6",
        erb_radius: 1.0,
        cap_db: 6.0,
    },
    Recipe {
        name: "erb025-cap9",
        erb_radius: 0.25,
        cap_db: 9.0,
    },
    Recipe {
        name: "erb050-cap9",
        erb_radius: 0.5,
        cap_db: 9.0,
    },
];

struct Correction {
    filters: [Pair; 2],
    discarded: f64,
    gains: [Vec<f64>; 2],
}

fn taper(frequency: f64) -> f64 {
    let smooth = |x: f64| {
        let t = x.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    smooth((frequency - 80.0) / 70.0) * smooth((18000.0 - frequency) / 3000.0)
}

fn prepare(model: &Model, recipe: Recipe) -> Correction {
    assert!(recipe.erb_radius > 0.0 && recipe.cap_db > 0.0);
    // Point-source passthrough must not acquire a newly fitted response.
    if model.filters[1].iter().flatten().all(|v| *v == 0.0) {
        return Correction {
            filters: model.filters.clone(),
            discarded: 0.0,
            gains: std::array::from_fn(|_| vec![1.0; FFT / 2 + 1]),
        };
    }
    let input = model.filters.each_ref().map(spectrum);
    let erb: Vec<_> = (0..=FFT / 2)
        .map(|k| {
            let hz = k as f64 * 48000.0 / FFT as f64;
            21.4 * (1.0 + 0.00437 * hz).log10()
        })
        .collect();
    let cap = recipe.cap_db * std::f64::consts::LN_10 / 20.0;
    let gains: [Vec<f64>; 2] = std::array::from_fn(|ear| {
        let reference: Vec<_> = model
            .target
            .iter()
            .map(|s| if ear == 0 { s.left } else { s.right })
            .collect();
        let floor = reference.iter().copied().fold(0.0, f64::max).max(1e-30) * 1e-12;
        let raw: Vec<_> = (0..=FFT / 2)
            .map(|k| {
                let h = input[0][ear][k]
                    + input[1][ear][k] * decorrelator_response(SHORT, k as f64 / FFT as f64);
                (0.5 * (reference[k].max(floor) / h.norm_sqr().max(floor)).ln()).clamp(-cap, cap)
            })
            .collect();
        (0..=FFT / 2)
            .map(|k| {
                let begin = erb.partition_point(|value| *value < erb[k] - recipe.erb_radius);
                let end = erb.partition_point(|value| *value <= erb[k] + recipe.erb_radius);
                let (mut value, mut norm) = (0.0, 0.0);
                for j in begin..end {
                    let weight = (1.0 - (erb[k] - erb[j]).abs() / recipe.erb_radius)
                        .max(0.0)
                        .powi(2);
                    value += raw[j] * weight;
                    norm += weight;
                }
                let amount = taper(k as f64 * 48000.0 / FFT as f64);
                (value / norm.max(1e-30) * amount).exp()
            })
            .collect()
    });
    let inverse = FftPlanner::new().plan_fft_inverse(FFT);
    let (mut discarded, mut total) = (0.0, 0.0);
    let filters = std::array::from_fn(|column| {
        std::array::from_fn(|ear| {
            let mut bins = input[column][ear].clone();
            for k in 0..=FFT / 2 {
                bins[k] *= gains[ear][k];
                if k == 0 || k == FFT / 2 {
                    bins[k].im = 0.0;
                } else {
                    bins[FFT - k] = bins[k].conj();
                }
            }
            inverse.process(&mut bins);
            for (i, sample) in bins.iter().enumerate() {
                let energy = (sample.re / FFT as f64).powi(2);
                total += energy;
                if i >= TAPS {
                    discarded += energy;
                }
            }
            bins[..TAPS]
                .iter()
                .map(|s| (s.re / FFT as f64) as f32)
                .collect()
        })
    });
    Correction {
        filters,
        discarded: discarded / total.max(1e-30),
        gains,
    }
}

fn transfer_error(filters: &[Pair; 2], actual: &Spectrum) -> f64 {
    let f = filters.each_ref().map(spectrum);
    let (mut error, mut reference) = (0.0, 0.0);
    for k in 0..=FFT / 2 {
        for ear in 0..2 {
            let h =
                f[0][ear][k] + f[1][ear][k] * decorrelator_response(SHORT, k as f64 / FFT as f64);
            error += (actual[ear][k] - h).norm_sqr();
            reference += h.norm_sqr();
        }
    }
    (error / reference.max(1e-30)).sqrt()
}

/// Collapse the two mono-derived branches into a single stereo response and
/// remove ONLY the prototype's explicit delay, retaining measured arrival time.
fn fused(correction: &Correction) -> (Pair, f64) {
    let input = correction.filters.each_ref().map(spectrum);
    let inverse = FftPlanner::new().plan_fft_inverse(FFT);
    let (mut discarded, mut total) = (0.0, 0.0);
    let pair = std::array::from_fn(|ear| {
        let mut bins = vec![C::default(); FFT];
        for k in 0..=FFT / 2 {
            let advance = C::from_polar(
                1.0,
                std::f64::consts::TAU * k as f64 * DELAY as f64 / FFT as f64,
            );
            let h = (input[0][ear][k]
                + input[1][ear][k] * decorrelator_response(SHORT, k as f64 / FFT as f64))
                * advance;
            bins[k] = if k == 0 || k == FFT / 2 {
                C::new(h.re, 0.0)
            } else {
                h
            };
            if k > 0 && k < FFT / 2 {
                bins[FFT - k] = h.conj();
            }
        }
        inverse.process(&mut bins);
        for (i, sample) in bins.iter().enumerate() {
            let energy = (sample.re / FFT as f64).powi(2);
            total += energy;
            if i >= TAPS {
                discarded += energy;
            }
        }
        bins[..TAPS]
            .iter()
            .map(|s| (s.re / FFT as f64) as f32)
            .collect()
    });
    (pair, discarded / total.max(1e-30))
}

fn phase_change(actual: &Spectrum, reference: &Spectrum) -> Value {
    let (mut numerator, mut denominator, mut maximum) = (0.0, 0.0, 0.0_f64);
    for k in 1..FFT / 2 {
        let hz = k as f64 * 48000.0 / FFT as f64;
        if !(200.0..=1500.0).contains(&hz) {
            continue;
        }
        let a = actual[0][k] * actual[1][k].conj();
        let r = reference[0][k] * reference[1][k].conj();
        let phase = (a * r.conj()).arg();
        let omega = std::f64::consts::TAU * k as f64 / FFT as f64;
        let weight = r.norm();
        numerator += weight * omega * phase;
        denominator += weight * omega * omega;
        maximum = maximum.max(phase.abs());
    }
    json!({"lowBandItdChangeUs":-numerator/denominator.max(1e-30)/48000.0*1e6,
        "maximumLowBandCrossPhaseChangeRadians":maximum})
}

fn scene(set: &NativeHrtfSet, name: &str, group: &str, d: Direction) -> Value {
    let model = Model::prepare(set, d);
    let baseline = single_input_covariance(&spectrum(&model.legacy));
    let reference_filters = [model.legacy.clone(), [vec![0.0; TAPS], vec![0.0; TAPS]]];
    let baseline_transient = transient(&impulse(&reference_filters, SHORT));
    let short_response = impulse(&model.filters, SHORT);
    let short_spectrum = impulse_spectrum(&short_response);
    let long_response = impulse(&model.filters, [149, 379]);
    let mut variants = Vec::new();
    for recipe in RECIPES {
        let correction = prepare(&model, recipe);
        let response = impulse(&correction.filters, SHORT);
        let actual = impulse_spectrum(&response);
        let analytic_error = transfer_error(&correction.filters, &actual);
        assert!(analytic_error < 1e-5);
        let t = transient(&response);
        let db = |v: f64| 20.0 * v.log10();
        let maximum = correction
            .gains
            .iter()
            .flatten()
            .copied()
            .fold(0.0, f64::max);
        let minimum = correction
            .gains
            .iter()
            .flatten()
            .copied()
            .fold(f64::INFINITY, f64::min);
        variants.push(json!({"name":recipe.name,"erbRadius":recipe.erb_radius,"capDb":recipe.cap_db,
            "mono":bands(&single_input_covariance(&actual),&model.target),"transient":t,
            "addedCentroidMs":t["centroidMs"].as_f64().unwrap()-baseline_transient["centroidMs"].as_f64().unwrap(),
            "discardedCorrectionEnergyFraction":correction.discarded,
            "maximumCoefficientGainDb":db(maximum),"minimumCoefficientGainDb":db(minimum),
            "nativeAnalyticRelativeError":analytic_error,"phase":phase_change(&actual,&short_spectrum)}));
        if recipe.name == "erb025-cap9" {
            let (pair, loss) = fused(&correction);
            let response = impulse(&[pair, [vec![0.0; TAPS], vec![0.0; TAPS]]], SHORT);
            let fused_actual = impulse_spectrum(&response);
            let t = transient(&response);
            let row = variants.last_mut().unwrap();
            row["fused"] = json!({"mono":bands(&single_input_covariance(&fused_actual),&model.target),
                "transient":t,"addedCentroidMs":t["centroidMs"].as_f64().unwrap()-baseline_transient["centroidMs"].as_f64().unwrap(),
                "discardedCorrectionEnergyFraction":loss,"phase":phase_change(&fused_actual,&actual)});
            let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
            let prepared = crate::object_extent::prepare(d, |position| {
                let point = Direction {
                    position,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                    ..d
                };
                let gains = solver.pan(spatial::head_relative_adm(position, d.head), 0.0);
                let (l, r) = set
                    .diagnostic_legacy_extent()
                    .directional_dry_compact(
                        point,
                        solver.layout(),
                        gains,
                        [0.0; vbap::MAX_BUS_COUNT],
                    )
                    .unwrap();
                [l, r]
            });
            let response = impulse(&[prepared.pair, [vec![0.0; TAPS], vec![0.0; TAPS]]], SHORT);
            let t = transient(&response);
            let actual_production = impulse_spectrum(&response);
            let gains = solver.pan(spatial::head_relative_adm(d.position, d.head), 0.0);
            let (l, r) = set
                .directional_dry_compact(d, solver.layout(), gains, [0.0; vbap::MAX_BUS_COUNT])
                .unwrap();
            let integrated = impulse_spectrum(&impulse(
                &[[l, r], [vec![0.0; TAPS], vec![0.0; TAPS]]],
                SHORT,
            ));
            let mut delta = 0.0;
            let mut energy = 0.0;
            for ear in 0..2 {
                for k in 0..=FFT / 2 {
                    delta += (integrated[ear][k] - actual_production[ear][k]).norm_sqr();
                    energy += actual_production[ear][k].norm_sqr();
                }
            }
            let integration_error = (delta / energy.max(1e-30)).sqrt();
            assert!(
                integration_error < 1e-5,
                "native integration differs: {name}, {integration_error}"
            );
            row["production"] = json!({"mono":bands(&single_input_covariance(&actual_production),&model.target),
                "transient":t,"addedCentroidMs":t["centroidMs"].as_f64().unwrap()-baseline_transient["centroidMs"].as_f64().unwrap(),
                "discardedCorrectionEnergyFraction":prepared.discarded_fraction,"phase":phase_change(&actual_production,&actual),
                "nativeIntegrationRelativeError":integration_error,"taps":crate::object_extent::TAPS});
        }
    }
    json!({"name":name,"group":group,"widthDegrees":d.width,"heightDegrees":d.height,"head":d.head,
        "baseline":bands(&baseline,&model.target),"baselineTransient":baseline_transient,
        "uncorrectedShort":bands(&single_input_covariance(&short_spectrum),&model.target),
        "previousLong":bands(&single_input_covariance(&impulse_spectrum(&long_response)),&model.target),
        "variants":variants})
}

#[test]
fn point_and_silence_do_not_acquire_spectral_correction() {
    let set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    let model = Model::prepare(&set, base([0.3, 1.0, 0.2]));
    for recipe in RECIPES {
        let c = prepare(&model, recipe);
        assert_eq!(c.filters, model.filters);
        assert!(c.gains.iter().flatten().all(|v| *v == 1.0));
        let mut renderer = Renderer::new(&c.filters, SHORT);
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        for _ in 0..6 {
            renderer.process(&[0.0; BLOCK], &mut l, &mut r);
            assert_eq!(l, [0.0; BLOCK]);
            assert_eq!(r, [0.0; BLOCK]);
        }
    }
}

#[test]
fn coefficient_correction_is_bounded_and_retains_the_declared_native_transfer() {
    let set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    let model = Model::prepare(
        &set,
        Direction {
            width: 60.0,
            height: 20.0,
            ..base([0.3, 1.0, 0.2])
        },
    );
    for recipe in RECIPES {
        let c = prepare(&model, recipe);
        let bound = 10.0_f64.powf(recipe.cap_db / 20.0);
        assert!(
            c.gains
                .iter()
                .flatten()
                .all(|&g| g.is_finite() && g >= 1.0 / bound - 1e-12 && g <= bound + 1e-12)
        );
        assert_eq!(c.gains[0][0], 1.0);
        assert_eq!(c.gains[1][FFT / 2], 1.0);
        let response = impulse(&c.filters, SHORT);
        assert!(transfer_error(&c.filters, &impulse_spectrum(&response)) < 1e-5);
    }
}

#[test]
#[ignore = "explicit short-decorrelator compensation sweep; requires SDA_SHORT_EXTENT_DIR"]
fn measured_short_decorrelation_compensation() {
    let directory = std::path::PathBuf::from(std::env::var_os("SDA_SHORT_EXTENT_DIR").unwrap());
    assert!(directory.is_dir());
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
    let set = NativeHrtfSet::load_calibrated(&manifest).unwrap();
    let mut rows = Vec::new();
    for (name, position) in [
        ("front", [0.0, 1.0, 0.0]),
        ("left", [-1.0, 0.0, 0.0]),
        ("rear", [0.0, -1.0, 0.0]),
        ("upper", [0.0, 0.5, 0.8660254]),
        ("lower", [0.0, 0.5, -0.8660254]),
    ] {
        let group = if name == "upper" || name == "lower" {
            "reusedValidation"
        } else {
            "selection"
        };
        for width in [30.0, 60.0, 90.0] {
            for height in [0.0, 30.0] {
                rows.push(scene(
                    &set,
                    name,
                    group,
                    Direction {
                        width,
                        height,
                        depth: 0.25,
                        ..base(position)
                    },
                ));
            }
        }
    }
    // These bearings, extents and head poses were absent from the preceding
    // round and are excluded from recipe selection in this round as well.
    for (name, position) in [
        ("right-front", [0.70710677, 0.70710677, 0.0]),
        ("left-rear", [-0.70710677, -0.70710677, 0.0]),
        ("right-upper", [0.4, 0.3, 0.8660254]),
        ("left-lower", [-0.4, 0.3, -0.8660254]),
    ] {
        for width in [45.0, 75.0] {
            for yaw in [-20.0_f32, 20.0] {
                let angle = yaw.to_radians() / 2.0;
                let head = Some([0.0, 0.0, angle.sin(), angle.cos()]);
                rows.push(scene(
                    &set,
                    name,
                    "priorFreshValidation",
                    Direction {
                        width,
                        height: 15.0,
                        depth: 0.25,
                        head,
                        ..base(position)
                    },
                ));
            }
        }
    }
    for (name, position) in [
        ("near-front-upper", [0.2, 0.9, 0.38729835]),
        ("far-left-rear", [-0.8, -0.2, 0.56568545]),
        ("rear-upper", [0.3, -0.3, 0.9055385]),
        ("rear-lower", [-0.3, -0.3, -0.9055385]),
    ] {
        for width in [35.0, 95.0] {
            for yaw in [-35.0_f32, 35.0] {
                let angle = yaw.to_radians() / 2.0;
                rows.push(scene(
                    &set,
                    name,
                    "freshValidation",
                    Direction {
                        width,
                        height: 45.0,
                        depth: 0.25,
                        head: Some([0.0, 0.0, angle.sin(), angle.cos()]),
                        ..base(position)
                    },
                ));
            }
        }
    }
    std::fs::write(directory.join("short-compensation.json"),serde_json::to_vec_pretty(&json!({
        "baseline":crate::BUILD_REVISION,"manifest":manifest,"sampleRate":48000,"extraFilterDelaySamples":DELAY,
        "scope":"Test-only fixed HRTF/extent spectral correction of a mono-derived 23/71 allpass second input. Six initial recipes plus two 9dB-cap candidates following observed saturation. Reuses previous model target and unchanged gates. Upper/lower and first 16 geometry/head-pose scenes have been seen; a further 16 geometry/head-pose scenes are separate validation. No song analysis, master gain controller, PCM persistence or playback integration.",
        "scenes":rows
    })).unwrap()).unwrap();
}
