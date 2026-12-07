//! Fixed mono extent filter preparation in native code. No programme samples,
//! level analysis or runtime decorrelator: the two linear branches are fused
//! into the object's existing stereo convolver, on the measured HRIR timeline.
use crate::{directional::Direction, spatial};
use rustfft::{Fft, FftPlanner, num_complex::Complex64 as C};
use std::sync::{Arc, OnceLock};

pub(crate) const ALGORITHM: &str = "native-covariance-extent-erb025-cap9-fused-v1";
// Leave 480 taps for downstream calibration while keeping the bundled shared
// profile inside its existing two 1024-sample convolution partitions.
pub(crate) const TAPS: usize = 1536;
const FFT: usize = 2048;
const BINS: usize = FFT / 2 + 1;
type Pair = [Vec<f32>; 2];

struct Plans {
    forward: Arc<dyn Fft<f64>>,
    inverse: Arc<dyn Fft<f64>>,
    allpass: Vec<C>,
    smoothing: Vec<Vec<(usize, f64)>>,
    taper: Vec<f64>,
}
fn plans() -> &'static Plans {
    static PLANS: OnceLock<Plans> = OnceLock::new();
    PLANS.get_or_init(|| {
        let mut planner = FftPlanner::new();
        let erb: Vec<_> = (0..BINS)
            .map(|k| 21.4 * (1.0 + 0.00437 * k as f64 * 48000.0 / FFT as f64).log10())
            .collect();
        let smooth = |x: f64| {
            let t = x.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        Plans {
            forward: planner.plan_fft_forward(FFT),
            inverse: planner.plan_fft_inverse(FFT),
            allpass: (0..BINS)
                .map(|k| {
                    [23, 71]
                        .into_iter()
                        .map(|n| {
                            let z = C::from_polar(
                                1.0,
                                -std::f64::consts::TAU * k as f64 * n as f64 / FFT as f64,
                            );
                            (z - 0.5) / (C::new(1.0, 0.0) - z * 0.5)
                        })
                        .product()
                })
                .collect(),
            smoothing: (0..BINS)
                .map(|k| {
                    let begin = erb.partition_point(|e| *e < erb[k] - 0.25);
                    let end = erb.partition_point(|e| *e <= erb[k] + 0.25);
                    let mut row: Vec<_> = (begin..end)
                        .map(|j| (j, (1.0 - (erb[k] - erb[j]).abs() / 0.25).max(0.0).powi(2)))
                        .collect();
                    let norm = row.iter().map(|p| p.1).sum::<f64>();
                    for p in &mut row {
                        p.1 /= norm;
                    }
                    row
                })
                .collect(),
            taper: (0..BINS)
                .map(|k| {
                    let hz = k as f64 * 48000.0 / FFT as f64;
                    smooth((hz - 80.0) / 70.0) * smooth((18000.0 - hz) / 3000.0)
                })
                .collect(),
        }
    })
}

#[derive(Clone, Copy, Default)]
struct Covariance {
    left: f64,
    right: f64,
    cross: C,
}

fn factor(s: Covariance, center: [C; 2]) -> [[C; 2]; 2] {
    let det = (s.left * s.right - s.cross.norm_sqr()).max(0.0).sqrt();
    let denominator = (s.left + s.right + 2.0 * det).max(0.0).sqrt();
    if denominator < 1e-20 {
        return [[C::default(); 2]; 2];
    }
    let (a, b, c) = (
        (s.left + det) / denominator,
        (s.right + det) / denominator,
        s.cross / denominator,
    );
    let norm = (center[0].norm_sqr() + center[1].norm_sqr()).sqrt();
    let u = if norm > 1e-20 {
        center.map(|v| v / norm)
    } else {
        [C::new(1.0, 0.0), C::default()]
    };
    let phase = |i: usize| {
        let magnitude = center[i].norm();
        if magnitude > 1e-20 {
            center[i] / magnitude
        } else if norm > 1e-20 {
            center[1 - i] / center[1 - i].norm()
        } else {
            C::new(1.0, 0.0)
        }
    };
    let v = [-phase(0) * u[1].norm(), phase(1) * u[0].norm()];
    [u, v].map(|column| {
        [
            column[0] * a + column[1] * c,
            column[0] * c.conj() + column[1] * b,
        ]
    })
}

/// The weights and angular geometry match Grid's legacy footprint. Merge
/// repeated directions before FFT; all prepared data are HRTF coefficients.
fn points(d: Direction) -> Vec<([f32; 3], f64)> {
    let mut points = vec![(d.position, 1.0 / 3.0)];
    for (az, el, r) in [
        (-0.5, 0.0, 1.0),
        (0.5, 0.0, 1.0),
        (0.0, -0.5, 1.0),
        (0.0, 0.5, 1.0),
        (-0.5, 0.0, 1.0 - d.depth * 0.5),
        (0.5, 0.0, 1.0 - d.depth * 0.5),
        (-0.5, 0.0, 1.0 + d.depth * 0.5),
        (0.5, 0.0, 1.0 + d.depth * 0.5),
    ] {
        let p = if az * d.width == 0.0 && el * d.height == 0.0 {
            d.position
        } else {
            spatial::footprint_direction(d.position, az * d.width / r, el * d.height / r)
        };
        if let Some(point) = points.iter_mut().find(|point| point.0 == p) {
            point.1 += 1.0 / 12.0;
        } else {
            points.push((p, 1.0 / 12.0));
        }
    }
    points
}

pub(crate) struct Prepared {
    pub pair: Pair,
    // Coefficient validity guard, never derived from source PCM.
    pub discarded_fraction: f64,
}

/// `at` provides point-source measured interpolation BEFORE route calibration.
/// Zero extent is an exact passthrough, including original length and timing.
pub(crate) fn prepare(d: Direction, mut at: impl FnMut([f32; 3]) -> Pair) -> Prepared {
    if d.width == 0.0 && d.height == 0.0 {
        return Prepared {
            pair: at(d.position),
            discarded_fraction: 0.0,
        };
    }
    let plans = plans();
    let mut scratch = vec![
        C::default();
        plans
            .forward
            .get_inplace_scratch_len()
            .max(plans.inverse.get_inplace_scratch_len())
    ];
    let mut target = vec![Covariance::default(); BINS];
    let mut center: [Vec<C>; 2] = std::array::from_fn(|_| Vec::new());
    for (index, (p, weight)) in points(d).into_iter().enumerate() {
        let pair = at(p);
        let spectra: [Vec<C>; 2] = pair.map(|samples| {
            let mut bins = vec![C::default(); FFT];
            for (bin, sample) in bins.iter_mut().zip(samples) {
                bin.re = f64::from(sample);
            }
            plans.forward.process_with_scratch(&mut bins, &mut scratch);
            bins
        });
        for k in 0..BINS {
            target[k].left += spectra[0][k].norm_sqr() * weight;
            target[k].right += spectra[1][k].norm_sqr() * weight;
            target[k].cross += spectra[0][k] * spectra[1][k].conj() * weight;
        }
        if index == 0 {
            center = spectra;
        }
    }
    let mut transfer: [Vec<C>; 2] = std::array::from_fn(|_| vec![C::default(); FFT]);
    for k in 0..BINS {
        let f = factor(target[k], [center[0][k], center[1][k]]);
        for ear in 0..2 {
            transfer[ear][k] = f[0][ear] + f[1][ear] * plans.allpass[k];
        }
    }
    let cap = 9.0 * std::f64::consts::LN_10 / 20.0;
    let (mut discarded, mut total) = (0.0, 0.0);
    let pair = std::array::from_fn(|ear| {
        let reference: Vec<_> = target
            .iter()
            .map(|s| if ear == 0 { s.left } else { s.right })
            .collect();
        let floor = reference.iter().copied().fold(0.0, f64::max).max(1e-30) * 1e-12;
        let raw: Vec<_> = (0..BINS)
            .map(|k| {
                (0.5 * (reference[k].max(floor) / transfer[ear][k].norm_sqr().max(floor)).ln())
                    .clamp(-cap, cap)
            })
            .collect();
        let bins = &mut transfer[ear];
        for k in 0..BINS {
            let correction = plans.smoothing[k]
                .iter()
                .map(|&(j, w)| raw[j] * w)
                .sum::<f64>();
            bins[k] *= (correction * plans.taper[k]).exp();
            if k == 0 || k == FFT / 2 {
                bins[k].im = 0.0;
            } else {
                bins[FFT - k] = bins[k].conj();
            }
        }
        plans.inverse.process_with_scratch(bins, &mut scratch);
        for (i, sample) in bins.iter().enumerate() {
            let e = (sample.re / FFT as f64).powi(2);
            total += e;
            if i >= TAPS {
                discarded += e;
            }
        }
        bins[..TAPS]
            .iter()
            .map(|s| (s.re / FFT as f64) as f32)
            .collect()
    });
    Prepared {
        pair,
        discarded_fraction: discarded / total.max(1e-30),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{hrtf::NativeHrtfSet, vbap};

    fn set() -> NativeHrtfSet {
        NativeHrtfSet::load_calibrated(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json"),
        )
        .unwrap()
    }
    fn direction() -> Direction {
        Direction {
            position: [0.3, 0.8, 0.2],
            head: None,
            width: 60.0,
            height: 30.0,
            depth: 0.25,
            diffuse: 0.0,
            horizontal_only: false,
            perceptual_width: true,
        }
    }
    fn response(set: &NativeHrtfSet, d: Direction) -> Pair {
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        let gains = solver.pan(spatial::head_relative_adm(d.position, d.head), 0.0);
        let (l, r) = set
            .directional_dry_compact(d, solver.layout(), gains, [0.0; vbap::MAX_BUS_COUNT])
            .unwrap();
        [l, r]
    }
    fn error(a: &Pair, b: &Pair) -> f64 {
        (0..2)
            .flat_map(|e| {
                (0..a[e].len().max(b[e].len())).map(move |i| {
                    (f64::from(*a[e].get(i).unwrap_or(&0.0))
                        - f64::from(*b[e].get(i).unwrap_or(&0.0)))
                    .powi(2)
                })
            })
            .sum::<f64>()
            .sqrt()
    }

    #[test]
    fn shared_extent_preserves_points_opt_out_and_unsupported_policies() {
        let set = set();
        let legacy = set.diagnostic_legacy_extent();
        let base = direction();
        assert!(set.directional_filter_len() <= 2 * crate::convolution::DEFAULT_PARTITION);
        for d in [
            Direction {
                width: 0.0,
                height: 0.0,
                ..base
            },
            Direction {
                perceptual_width: false,
                ..base
            },
            Direction {
                diffuse: 0.5,
                ..base
            },
            Direction {
                horizontal_only: true,
                ..base
            },
        ] {
            assert_eq!(error(&response(&set, d), &response(&legacy, d)), 0.0);
        }
        assert!(error(&response(&set, base), &response(&legacy, base)) > 1e-3);
        assert_eq!(
            response(&set, base),
            response(&set.preparation_snapshot(), base)
        );
        // Small extent must approach the original measured point response.
        let point = response(
            &set,
            Direction {
                width: 0.0,
                height: 0.0,
                ..base
            },
        );
        let small = response(
            &set,
            Direction {
                width: 0.001,
                height: 0.001,
                ..base
            },
        );
        let energy = point
            .iter()
            .flatten()
            .map(|v| f64::from(*v).powi(2))
            .sum::<f64>()
            .sqrt();
        assert!(error(&point, &small) / energy < 0.005);
    }

    #[test]
    fn fused_filter_preserves_linear_native_histories_across_moving_transitions() {
        use crate::convolution::{
            DEFAULT_PARTITION as BLOCK, StereoPartitionedConvolver as Convolver,
        };
        let set = set();
        let zero = vec![0.0; set.directional_filter_len()];
        let mut separate =
            std::array::from_fn::<_, 2, _>(|_| Convolver::new(&zero, &zero, BLOCK).unwrap());
        let mut combined = Convolver::new(&zero, &zero, BLOCK).unwrap();
        let mut silent = Convolver::new(&zero, &zero, BLOCK).unwrap();
        let mut maximum = 0.0_f32;
        for block in 0..28 {
            if block % 4 == 0 && block < 20 {
                let angle = (block as f32 * 19.0).to_radians();
                let d = Direction {
                    position: [angle.sin(), angle.cos(), 0.2],
                    width: 20.0 + block as f32 * 3.0,
                    head: Some([0.0, 0.0, (angle * 0.1).sin(), (angle * 0.1).cos()]),
                    ..direction()
                };
                let pair = response(&set, d);
                for c in separate.iter_mut().chain([&mut combined, &mut silent]) {
                    c.transition_to_pair(&pair[0], &pair[1], 128);
                }
            }
            let inputs: [Vec<f32>; 2] = std::array::from_fn(|s| {
                (0..BLOCK)
                    .map(|i| {
                        if block >= 19 {
                            0.0
                        } else {
                            ((block * BLOCK + i) as f32 * (0.041 + s as f32 * 0.013)).sin() * 0.01
                        }
                    })
                    .collect()
            });
            let sum: Vec<_> = inputs[0]
                .iter()
                .zip(&inputs[1])
                .map(|(a, b)| a + b)
                .collect();
            let mut expected = [vec![0.0; BLOCK], vec![0.0; BLOCK]];
            for (c, x) in separate.iter_mut().zip(&inputs) {
                let [l, r] = &mut expected;
                c.process_block(x, l, r).unwrap();
            }
            let mut actual = [vec![0.0; BLOCK], vec![0.0; BLOCK]];
            let [l, r] = &mut actual;
            combined.process_block(&sum, l, r).unwrap();
            for (a, b) in actual.iter().flatten().zip(expected.iter().flatten()) {
                maximum = maximum.max((a - b).abs());
                assert!(a.is_finite());
            }
            let mut quiet = [vec![0.0; BLOCK], vec![0.0; BLOCK]];
            let [l, r] = &mut quiet;
            silent.process_block(&[0.0; BLOCK], l, r).unwrap();
            assert!(quiet.iter().flatten().all(|v| *v == 0.0));
            if block == 27 {
                assert!(actual.iter().flatten().all(|v| v.abs() < 1e-7));
            }
        }
        assert!(
            maximum < 2e-7,
            "private convolution histories or transitions differ: {maximum}"
        );
    }

    #[test]
    #[ignore = "explicit release timing measurement; requires SDA_EXTENT_PERF_FILE"]
    fn measured_extent_preparation_budget() {
        let set = set();
        let legacy = set.diagnostic_legacy_extent();
        let mut results = Vec::new();
        for (name, set) in [("legacy", &legacy), ("fused", &set)] {
            let mut elapsed = Vec::new();
            let mut checksum = 0.0;
            for i in 0..192 {
                let angle = (i as f32 * 7.0).to_radians();
                let d = Direction {
                    position: [angle.sin(), angle.cos(), 0.2],
                    ..direction()
                };
                let start = std::time::Instant::now();
                let pair = std::hint::black_box(response(&set, d));
                if i >= 32 {
                    elapsed.push(start.elapsed().as_secs_f64() * 1e3);
                }
                checksum += pair[0][200];
            }
            elapsed.sort_by(f64::total_cmp);
            results.push(
                serde_json::json!({"name":name,"samples":elapsed.len(),"p50Ms":elapsed[80],
                "p95Ms":elapsed[152],"maxMs":elapsed[159],"checksum":checksum}),
            );
        }
        // Include coefficient preparation, filter transition and convolution.
        // The existing caller-participating executor has two concurrent lanes
        // here, matching its iOS work division (not iPhone hardware timing).
        use crate::convolution::{
            DEFAULT_PARTITION as BLOCK, StereoPartitionedConvolver as Convolver,
        };
        for count in [8, 16] {
            let zero = vec![0.0; set.directional_filter_len()];
            let mut objects: Vec<_> = (0..count)
                .map(|i| {
                    (
                        i,
                        Convolver::new(&zero, &zero, BLOCK).unwrap(),
                        [vec![0.0; BLOCK], vec![0.0; BLOCK]],
                    )
                })
                .collect();
            let input: Vec<_> = (0..BLOCK)
                .map(|i| (i as f32 * 0.041).sin() * 0.001)
                .collect();
            let mut elapsed = Vec::new();
            for block in 0..64 {
                let start = std::time::Instant::now();
                crate::audio_executor::run(&mut objects, |object| {
                    let angle = ((object.0 + block) as f32 * 7.0).to_radians();
                    let pair = response(
                        &set,
                        Direction {
                            position: [angle.sin(), angle.cos(), 0.2],
                            ..direction()
                        },
                    );
                    object.1.transition_to_pair(&pair[0], &pair[1], 128);
                    let [l, r] = &mut object.2;
                    l.fill(0.0);
                    r.fill(0.0);
                    object.1.process_block(&input, l, r)
                })
                .unwrap();
                if block >= 8 {
                    elapsed.push(start.elapsed().as_secs_f64() * 1e3);
                }
            }
            elapsed.sort_by(f64::total_cmp);
            results.push(serde_json::json!({"name":format!("fused-{count}-moving-objects"),"objects":count,
                "samples":elapsed.len(),"p50Ms":elapsed[28],"p95Ms":elapsed[53],"maxMs":elapsed[55],
                "includesFilterPreparationAndTransitionAndConvolution":true,"blockBudgetMs":BLOCK as f64/48.0}));
        }
        std::fs::write(
            std::env::var_os("SDA_EXTENT_PERF_FILE").unwrap(),
            serde_json::to_vec_pretty(&results).unwrap(),
        )
        .unwrap();
    }
}
