//! Explicit offline investigations motivated by the domestic literature review.
//! Only JSON metrics are persisted. No user audio, runtime scan, or new DSP cache.
use super::*;
use rustfft::{FftPlanner, num_complex::Complex64};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const RATE: f64 = 48000.;
const BLOCK: usize = convolution::DEFAULT_PARTITION;

fn directory() -> PathBuf {
    let path = PathBuf::from(
        std::env::var_os("SDA_LITERATURE_AUDIT_DIR").expect("explicit audit output required"),
    );
    assert!(path.is_dir());
    path
}
fn write(name: &str, value: Value) {
    std::fs::write(
        directory().join(name),
        serde_json::to_vec_pretty(&value).unwrap(),
    )
    .unwrap();
}
fn manifest() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")
}
fn fft(samples: &[f32], n: usize) -> Vec<Complex64> {
    let mut out = vec![Complex64::default(); n];
    for (a, &b) in out.iter_mut().zip(samples) {
        a.re = f64::from(b);
    }
    FftPlanner::new().plan_fft_forward(n).process(&mut out);
    out
}
fn energy(x: &[f32]) -> f64 {
    x.iter().map(|&v| f64::from(v).powi(2)).sum()
}
fn relative(a: &[f32], b: &[f32]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| f64::from(a - b).powi(2))
        .sum::<f64>()
        .sqrt()
        / energy(b).max(1e-30).sqrt()
}
fn spectra_metrics(l: &[Complex64], r: &[Complex64], low: f64, high: f64) -> Value {
    let n = l.len();
    let mut cross = vec![Complex64::default(); n];
    let (mut el, mut er) = (0., 0.);
    for k in 0..n {
        let f = k.min(n - k) as f64 * RATE / n as f64;
        if f >= low && f <= high {
            el += l[k].norm_sqr();
            er += r[k].norm_sqr();
            cross[k] = l[k].conj() * r[k];
        }
    }
    let denom = (el * er).sqrt();
    if denom < 1e-22 {
        return json!({"silent":true,"energy":(el+er)/n as f64});
    }
    FftPlanner::new().plan_fft_inverse(n).process(&mut cross);
    let at = |lag: i32| cross[lag.rem_euclid(n as i32) as usize].re / denom;
    let best = (-48..=48).max_by(|&a, &b| at(a).total_cmp(&at(b))).unwrap();
    let (a, b, c) = (at(best - 1), at(best), at(best + 1));
    let delta = if (a - 2. * b + c).abs() > 1e-12 {
        (0.5 * (a - c) / (a - 2. * b + c)).clamp(-0.5, 0.5)
    } else {
        0.
    };
    let max_abs = (-48..=48).map(|k| at(k).abs()).fold(0., f64::max);
    // No absolute-value operation on zero-lag correlation: anti-phase remains signed.
    json!({"silent":false,"energy":(el+er)/n as f64,"iacc":max_abs,"iacc0":at(0),
        "itdUs":(best as f64+delta)/RATE*1e6,"ildDb":10.*(el/er).log10(),
        "midSideDb":10.*((el+er+2.*cross[0].re).max(1e-30)/(el+er-2.*cross[0].re).max(1e-30)).log10()})
}
fn stereo_metrics(pcm: &[f32]) -> Value {
    let left: Vec<_> = pcm.chunks_exact(2).map(|p| p[0]).collect();
    let right: Vec<_> = pcm.chunks_exact(2).map(|p| p[1]).collect();
    let n = left.len().next_power_of_two() * 2; // Linear, rather than wrapped, short-lag correlation.
    let (l, r) = (fft(&left, n), fft(&right, n));
    json!({"low":spectra_metrics(&l,&r,200.,1500.),"mid":spectra_metrics(&l,&r,1500.,3000.),
        "high":spectra_metrics(&l,&r,3000.,15000.),"wide":spectra_metrics(&l,&r,200.,15000.),
        "peak":pcm.iter().map(|x|x.abs()).fold(0f32,f32::max)})
}
fn deepest_notch(h: &[Complex64]) -> Option<f64> {
    let n = h.len();
    let bin = RATE / n as f64;
    let db: Vec<_> = h
        .iter()
        .map(|h| 20. * h.norm().max(1e-10).log10())
        .collect();
    let smooth = |k: usize| (db[k - 1] + db[k] + db[k + 1]) / 3.;
    let radius = (500. / bin).round() as usize;
    ((3500. / bin) as usize..(14500. / bin) as usize)
        .filter_map(|k| {
            let x = smooth(k);
            let prominence = (smooth(k - radius) + smooth(k + radius)) / 2. - x;
            (x < smooth(k - 1) && x <= smooth(k + 1) && prominence > 3.).then_some((k, prominence))
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(k, _)| k as f64 * bin)
}
fn filter_error(predicted: &(Vec<f32>, Vec<f32>), reference: &hrtf::StereoIr) -> Value {
    let taps = reference.dry.len() / 2;
    let n = 2048;
    let p = [fft(&predicted.0, n), fft(&predicted.1, n)];
    let r = [
        fft(&reference.dry[..taps], n),
        fft(&reference.dry[taps..], n),
    ];
    let sd = |low: f64, high: f64| {
        let mut e = 0.;
        let mut count = 0;
        for ear in 0..2 {
            let floor = r[ear].iter().map(|h| h.norm()).fold(0., f64::max) * 1e-3;
            for k in 1..n / 2 {
                let f = k as f64 * RATE / n as f64;
                if f >= low && f <= high {
                    e += (20.
                        * (p[ear][k].norm().max(floor) / r[ear][k].norm().max(floor)).log10())
                    .powi(2);
                    count += 1;
                }
            }
        }
        (e / count as f64).sqrt()
    };
    let complex_error = p
        .iter()
        .flatten()
        .zip(r.iter().flatten())
        .map(|(a, b)| (*a - *b).norm_sqr())
        .sum::<f64>()
        / r.iter().flatten().map(|h| h.norm_sqr()).sum::<f64>();
    let pm = spectra_metrics(&p[0], &p[1], 200., 1500.);
    let rm = spectra_metrics(&r[0], &r[1], 200., 1500.);
    json!({"lowSdDb":sd(200.,1500.),"midSdDb":sd(1500.,3000.),"highSdDb":sd(3000.,15000.),
        "complexRelativeError":complex_error.sqrt(),"itdErrorUs":pm["itdUs"].as_f64().unwrap()-rm["itdUs"].as_f64().unwrap(),
        "ildErrorDb":pm["ildDb"].as_f64().unwrap()-rm["ildDb"].as_f64().unwrap(),
        "referenceNotchHz":[deepest_notch(&r[0]),deepest_notch(&r[1])],
        "predictedNotchHz":[deepest_notch(&p[0]),deepest_notch(&p[1])]})
}

// Investigation only: retain the current measured-waveform phase and low band,
// compare three neighbour magnitude estimators. Never enabled by playback.
fn spectral_candidate(
    original: &(Vec<f32>, Vec<f32>),
    spectra: &[[Vec<Complex64>; 2]],
    weights: &[(usize, f64)],
    method: usize,
    amount: f64,
) -> ((Vec<f32>, Vec<f32>), f64) {
    if weights.len() == 1 && (weights[0].1 - 1.).abs() < 1e-12 {
        return (original.clone(), 0.);
    }
    let n = 2048;
    let mut discarded = 0.;
    let mut total = 0.;
    let pair: [Vec<f32>; 2] = std::array::from_fn(|ear| {
        let input = if ear == 0 { &original.0 } else { &original.1 };
        let mut bins = fft(input, n);
        for k in 1..n / 2 {
            let frequency = k as f64 * RATE / n as f64;
            let rising = ((frequency - 2000.) / 1500.).clamp(0., 1.);
            let falling = ((18000. - frequency) / 3000.).clamp(0., 1.);
            let taper = |x: f64| x * x * (3. - 2. * x);
            let strength = amount * taper(rising) * taper(falling);
            let target = match method {
                0 => weights
                    .iter()
                    .map(|&(i, w)| w * spectra[i][ear][k].norm())
                    .sum::<f64>(),
                1 => weights
                    .iter()
                    .map(|&(i, w)| w * spectra[i][ear][k].norm().max(1e-8).ln())
                    .sum::<f64>()
                    .exp(),
                _ => weights
                    .iter()
                    .map(|&(i, w)| w * spectra[i][ear][k].norm_sqr())
                    .sum::<f64>()
                    .sqrt(),
            };
            let correction = (target.max(1e-8) / bins[k].norm().max(1e-8))
                .ln()
                .clamp(-2f64.ln(), 2f64.ln());
            bins[k] *= (correction * strength).exp();
            bins[n - k] = bins[k].conj();
        }
        FftPlanner::new().plan_fft_inverse(n).process(&mut bins);
        for (i, s) in bins.iter().enumerate() {
            let energy = (s.re / n as f64).powi(2);
            total += energy;
            if i >= input.len() {
                discarded += energy;
            }
        }
        bins[..input.len()]
            .iter()
            .map(|v| (v.re / n as f64) as f32)
            .collect()
    });
    (
        (pair[0].clone(), pair[1].clone()),
        discarded / total.max(1e-30),
    )
}

fn ring_weights(irs: &[hrtf::StereoIr], az: f64, el: f64, sine: bool) -> Vec<(usize, f64)> {
    let mut elevations: Vec<_> = irs.iter().map(|p| p.elevation).collect();
    elevations.sort_by(f64::total_cmp);
    elevations.dedup();
    let at = elevations.partition_point(|e| *e <= el);
    let lo = at.saturating_sub(1);
    let hi = at.min(elevations.len() - 1);
    let fraction = |t: f64, span: f64| {
        if sine && span < 179. {
            let a = ((1. - t) * span).to_radians().sin();
            let b = (t * span).to_radians().sin();
            if a + b > 1e-12 {
                return b / (a + b);
            }
        }
        t
    };
    let t = if lo == hi {
        0.
    } else {
        fraction(
            ((el - elevations[lo]) / (elevations[hi] - elevations[lo])).clamp(0., 1.),
            elevations[hi] - elevations[lo],
        )
    };
    let mut result = vec![];
    for (ring, vertical) in [(lo, 1. - t), (hi, t)] {
        if vertical < 1e-12 {
            continue;
        }
        let mut points: Vec<_> = irs
            .iter()
            .enumerate()
            .filter(|(_, p)| p.elevation == elevations[ring])
            .map(|(i, p)| (i, p.azimuth.rem_euclid(360.)))
            .collect();
        points.sort_by(|a, b| a.1.total_cmp(&b.1));
        if points.len() == 1 {
            result.push((points[0].0, vertical));
            continue;
        }
        let a = az.rem_euclid(360.);
        let at = points.partition_point(|p| p.1 <= a);
        let before = if at == 0 { points.len() - 1 } else { at - 1 };
        let after = at % points.len();
        let span = (points[after].1 - points[before].1).rem_euclid(360.);
        let along = (a - points[before].1).rem_euclid(360.);
        let f = fraction((along / span).clamp(0., 1.), span);
        for (i, w) in [
            (points[before].0, vertical * (1. - f)),
            (points[after].0, vertical * f),
        ] {
            if w > 1e-12 {
                result.push((i, w));
            }
        }
    }
    result.sort_by_key(|w| w.0);
    assert!((result.iter().map(|w| w.1).sum::<f64>() - 1.).abs() < 1e-8);
    result
}

#[test]
#[ignore = "offline ring and triangle weight candidates, no production policy change"]
fn geometric_interpolation_candidates() {
    let plan: Value =
        serde_json::from_slice(&std::fs::read(directory().join("holdout-plan.json")).unwrap())
            .unwrap();
    let manifest = PathBuf::from(plan["manifest"].as_str().unwrap());
    let data: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let irs: Vec<_> = data["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let bytes =
                std::fs::read(manifest.parent().unwrap().join(p["dry"].as_str().unwrap())).unwrap();
            hrtf::StereoIr {
                azimuth: p["azimuth"].as_f64().unwrap(),
                elevation: p["elevation"].as_f64().unwrap(),
                dry: bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect(),
                wet: vec![],
            }
        })
        .collect();
    assert_eq!(irs.len(), 542);
    let mut rows = vec![];
    for (fold_index, fold) in plan["folds"].as_array().unwrap().iter().enumerate() {
        let retained: Vec<_> = fold["training"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| irs[i.as_u64().unwrap() as usize].clone())
            .collect();
        let grid = directional::Grid::new(&retained)
            .with_consistent_waveform_interpolation()
            .with_triangle_support(Path::new(fold["triangles"].as_str().unwrap()), &retained)
            .unwrap();
        for i in fold["test"].as_array().unwrap() {
            let index = i.as_u64().unwrap() as usize;
            let r = &irs[index];
            let original = grid.interpolate(&retained, r.azimuth, r.elevation);
            let triangle = grid.weights_for_audit(r.azimuth, r.elevation);
            let linear = ring_weights(&retained, r.azimuth, r.elevation, false);
            let sine = ring_weights(&retained, r.azimuth, r.elevation, true);
            let mut half = vec![0.; retained.len()];
            for &(i, w) in triangle.iter().chain(&linear) {
                half[i] += w * 0.5;
            }
            let half: Vec<_> = half
                .into_iter()
                .enumerate()
                .filter(|(_, w)| *w > 1e-12)
                .collect();
            let mut power: Vec<_> = triangle.iter().map(|&(i, w)| (i, w.powf(1.3))).collect();
            let sum: f64 = power.iter().map(|w| w.1).sum();
            for w in &mut power {
                w.1 /= sum;
            }
            let base_energy = energy(&original.0) + energy(&original.1);
            let mut variants = vec![];
            for (method, weights) in [
                ("ring-linear", linear),
                ("ring-sine", sine),
                ("ring-half", half),
                ("triangle-power-1.3", power),
            ] {
                let p = grid.interpolate_weights_for_audit(&retained, weights);
                variants.push(json!({"method":method,"metrics":filter_error(&p,r),
                    "energyChangeDb":10.*((energy(&p.0)+energy(&p.1))/base_energy).log10()}));
            }
            rows.push(
                json!({"index":index,"fold":fold_index,"azimuth":r.azimuth,"elevation":r.elevation,
                "baseline":filter_error(&original,r),"variants":variants}),
            );
        }
    }
    write(
        "geometric-candidates.json",
        json!({"scope":"Four predefined geometry candidates; same measured waveforms and pairwise clock. Folds 0-3 for selection, 4-7 reserved for validation. No production policy change.","directions":rows}),
    );
}

#[test]
#[ignore = "offline phase-preserving interpolation candidates, no production policy change"]
fn phase_preserving_interpolation_candidates() {
    let plan: Value =
        serde_json::from_slice(&std::fs::read(directory().join("holdout-plan.json")).unwrap())
            .unwrap();
    let manifest = PathBuf::from(plan["manifest"].as_str().unwrap());
    let data: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    let irs: Vec<_> = data["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let bytes =
                std::fs::read(manifest.parent().unwrap().join(p["dry"].as_str().unwrap())).unwrap();
            hrtf::StereoIr {
                azimuth: p["azimuth"].as_f64().unwrap(),
                elevation: p["elevation"].as_f64().unwrap(),
                dry: bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect(),
                wet: vec![],
            }
        })
        .collect();
    assert_eq!(irs.len(), 542);
    let mut rows = vec![];
    for (fold_index, fold) in plan["folds"].as_array().unwrap().iter().enumerate() {
        let retained: Vec<_> = fold["training"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| irs[i.as_u64().unwrap() as usize].clone())
            .collect();
        let spectra: Vec<_> = retained
            .iter()
            .map(|ir| {
                let n = ir.dry.len() / 2;
                [fft(&ir.dry[..n], 2048), fft(&ir.dry[n..], 2048)]
            })
            .collect();
        let grid = directional::Grid::new(&retained)
            .with_consistent_waveform_interpolation()
            .with_triangle_support(Path::new(fold["triangles"].as_str().unwrap()), &retained)
            .unwrap();
        for i in fold["test"].as_array().unwrap() {
            let index = i.as_u64().unwrap() as usize;
            let r = &irs[index];
            let original = grid.interpolate(&retained, r.azimuth, r.elevation);
            let weights = grid.weights_for_audit(r.azimuth, r.elevation);
            let base_energy = energy(&original.0) + energy(&original.1);
            let mut variants = vec![];
            for method in 0..3 {
                for amount in [0.35, 0.7, 1.] {
                    let (p, discarded) =
                        spectral_candidate(&original, &spectra, &weights, method, amount);
                    let gain = 10. * ((energy(&p.0) + energy(&p.1)) / base_energy).log10();
                    variants.push(
                        json!({"method":method,"amount":amount,"metrics":filter_error(&p,r),
                    "discardedEnergyRatio":discarded,"energyChangeDb":gain}),
                    );
                }
            }
            rows.push(
                json!({"index":index,"fold":fold_index,"azimuth":r.azimuth,"elevation":r.elevation,
                "baseline":filter_error(&original,r),"variants":variants}),
            );
        }
        eprintln!("spectral candidates completed fold {fold_index}");
    }
    write(
        "spectral-candidates.json",
        json!({"scope":"Offline nine predefined high-band magnitude estimators on unchanged current phase, bounded +/-6dB full-strength correction, 2-3.5kHz/15-18kHz tapers. No production change. Folds 0-3 for selection; folds 4-7 reserved for validation. Same 542-direction holdout, no waveform/PCM persisted.","directions":rows}),
    );
}

#[test]
fn correlation_meter_preserves_sign_lag_and_silence() {
    let mut seed = 1234567u32;
    let mut x = vec![0.; 4096];
    for v in &mut x {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *v = seed as f32 / u32::MAX as f32 - 0.5;
    }
    let mut y = vec![0.; 4096];
    y[12..].copy_from_slice(&x[..4084]);
    let a = fft(&x, 8192);
    let b = fft(&y, 8192);
    let m = spectra_metrics(&a, &b, 200., 15000.);
    assert!((m["itdUs"].as_f64().unwrap() - 250.).abs() < 5.);
    let neg: Vec<_> = a.iter().map(|x| -x).collect();
    let m = spectra_metrics(&a, &neg, 200., 15000.);
    assert!(m["iacc0"].as_f64().unwrap() < -0.99999);
    assert!(m["iacc"].as_f64().unwrap() > 0.99999);
    assert_eq!(stereo_metrics(&[0.; 256])["low"]["silent"], true);
}

#[test]
#[ignore = "offline 542-direction held-out measurements; explicit SDA_LITERATURE_AUDIT_DIR"]
fn held_out_measured_directions() {
    let plan: Value =
        serde_json::from_slice(&std::fs::read(directory().join("holdout-plan.json")).unwrap())
            .unwrap();
    assert_eq!(
        Path::new(plan["manifest"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        manifest().canonicalize().unwrap()
    );
    let m: Value = serde_json::from_slice(&std::fs::read(manifest()).unwrap()).unwrap();
    let irs: Vec<_> = m["positions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let bytes = std::fs::read(
                manifest()
                    .parent()
                    .unwrap()
                    .join(p["dry"].as_str().unwrap()),
            )
            .unwrap();
            assert_eq!(bytes.len() % 4, 0);
            hrtf::StereoIr {
                azimuth: p["azimuth"].as_f64().unwrap(),
                elevation: p["elevation"].as_f64().unwrap(),
                dry: bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect(),
                wet: vec![],
            }
        })
        .collect();
    assert_eq!(irs.len(), 542);
    let mut seen = vec![0; 542];
    let mut rows = vec![];
    for fold in plan["folds"].as_array().unwrap() {
        let training: Vec<_> = fold["training"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i.as_u64().unwrap() as usize)
            .collect();
        let retained: Vec<_> = training.iter().map(|&i| irs[i].clone()).collect();
        let grid = directional::Grid::new(&retained)
            .with_consistent_waveform_interpolation()
            .with_triangle_support(Path::new(fold["triangles"].as_str().unwrap()), &retained)
            .unwrap();
        let min = retained.iter().map(|p| p.elevation).fold(90., f64::min);
        let max = retained.iter().map(|p| p.elevation).fold(-90., f64::max);
        for index in fold["test"].as_array().unwrap() {
            let i = index.as_u64().unwrap() as usize;
            assert!(!training.contains(&i));
            seen[i] += 1;
            let r = &irs[i];
            let p = grid.interpolate(&retained, r.azimuth, r.elevation);
            assert!(p.0.iter().chain(&p.1).all(|v| v.is_finite()));
            let unit = |a: f64, e: f64| {
                let (a, e) = (a.to_radians(), e.to_radians());
                [-a.sin() * e.cos(), a.cos() * e.cos(), e.sin()]
            };
            let target = unit(r.azimuth, r.elevation);
            let nearest = retained
                .iter()
                .max_by(|a, b| {
                    let dot = |p: &hrtf::StereoIr| {
                        unit(p.azimuth, p.elevation)
                            .iter()
                            .zip(target)
                            .map(|(a, b)| a * b)
                            .sum::<f64>()
                    };
                    dot(a).total_cmp(&dot(b))
                })
                .unwrap();
            let n = nearest.dry.len() / 2;
            rows.push(json!({"index":i,"azimuth":r.azimuth,"elevation":r.elevation,
                "outsideRetainedElevation":r.elevation<min||r.elevation>max,
                "current":filter_error(&p,r),"nearest":filter_error(&(nearest.dry[..n].to_vec(),nearest.dry[n..].to_vec()),r)}));
        }
    }
    assert!(seen.iter().all(|v| *v == 1));
    write(
        "holdout.json",
        json!({"scope":"Raw Apple 542 measured HRIR interpolation, eight rebuilt symmetric hulls, each target absent from its training grid. No shared clarity applied to either side. SD uses a -60dB reference-relative magnitude floor; raw complex error retains common-delay error. Notches are deepest >3dB local 500Hz prominence, not a perceptual score.","directions":rows}),
    );
}

fn quaternion(axis: usize, degrees: f32) -> [f32; 4] {
    let half = degrees.to_radians() / 2.;
    let mut q = [0., 0., 0., half.cos()];
    q[axis] = half.sin();
    q
}
fn noise(n: usize, mut seed: u32) -> Vec<f32> {
    (0..n)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            if i < 2 * BLOCK {
                0.
            } else {
                (seed as f64 / u32::MAX as f64 * 2. - 1.) as f32 * 0.002
            }
        })
        .collect()
}
fn engine(set: &hrtf::NativeHrtfSet, layout: vbap::LayoutId, presentation: bool) -> Engine {
    let mut e = Engine::new(48000, 2);
    e.set_layout(layout).unwrap();
    e.replace_hrtf(set.clone(), 0.).unwrap();
    e.set_spatial_enhancement(presentation).unwrap();
    e.set_direct_objects(true).unwrap();
    e.set_directional_hrtf(true);
    e.front_common.enabled = false;
    e.program_enabled = false;
    e.set_program_codec("eac3".into());
    e.direct_mix = 1.;
    e.head_pose = Some([0., 0., 0., 1.]);
    e.output_active = true;
    e.paused = false;
    e
}
fn source(e: &mut Engine, id: u32, position: [f32; 3], pcm: &[f32]) {
    let name = format!("obj:{id}");
    let mut s = Source {
        kind: SourceKind::Object,
        object_id: Some(id),
        position,
        gain: 1.,
        target_gain: 1.,
        availability: 1.,
        availability_target: 1.,
        continuous_mix: 1.,
        ..Default::default()
    };
    s.samples.write(0, 0, pcm);
    e.sources.insert(name.clone(), s);
    e.route_source_now(&name, 0).unwrap();
}

#[test]
#[ignore = "offline native pose acceptance/applied-filter/audio trace; explicit output directory"]
fn pose_acceptance_and_audible_response() {
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest())
        .unwrap()
        .diagnostic_without_spatial_residual();
    let n = 24 * BLOCK;
    let input = noise(n, 57231);
    let mut rows = vec![];
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        for (region, pos) in [
            ("front", [0., 1., 0.]),
            ("rear", [0., -1., 0.]),
            ("upper", [0., 0.5, 0.8660254]),
        ] {
            for axis in 0..3 {
                let run = |turn: bool| {
                    let mut e = engine(&set, layout, false);
                    source(&mut e, 1, pos, &input);
                    let mut out = vec![0.; n * 2];
                    let mut trace = vec![];
                    for frame in (0..n).step_by(BLOCK) {
                        if turn && (frame == 6 * BLOCK || frame == 14 * BLOCK) {
                            let q = quaternion(axis, if frame == 6 * BLOCK { 25. } else { 0. });
                            let sampled = Instant::now() - Duration::from_millis(4);
                            // Exercise the pending path deterministically. This is a
                            // simulated 21ms-old acceptance clock, not measured device time.
                            e.last_pose_apply = Some(Instant::now());
                            assert!(e.accept_head_pose(q, sampled, 0., 0));
                            trace.push(json!({"event":"nativeAccepted","commandFrame":frame,
                                "sampleAgeMs":4,"headBeforeApply":e.head_pose,"pending":e.pending_pose,
                                "activeFilterHead":e.sources["obj:1"].continuous.as_ref().and_then(|c|c.applied_route_for_audit()).map(|r|r.0.head)}));
                            e.last_pose_apply = Some(Instant::now() - Duration::from_millis(21));
                        }
                        e.render_into(&mut out[frame * 2..(frame + BLOCK) * 2], 2);
                        if turn
                            && ((6 * BLOCK..10 * BLOCK).contains(&frame)
                                || (14 * BLOCK..18 * BLOCK).contains(&frame))
                        {
                            trace.push(json!({"event":"renderedBlock","inputBlockStart":frame,"inputBlockEnd":frame+BLOCK,
                                "engineHead":e.head_pose,"pending":e.pending_pose,
                                "activeFilterHead":e.sources["obj:1"].continuous.as_ref().and_then(|c|c.applied_route_for_audit()).map(|r|r.0.head)}));
                        }
                    }
                    assert!(e.pending_pose.is_none());
                    assert_eq!(e.head_pose, Some([0., 0., 0., 1.]));
                    (out, trace)
                };
                let (baseline, _) = run(false);
                let (moved, trace) = run(true);
                // Independent inverse-axis geometry, rather than using the
                // production quaternion helper to manufacture its own oracle.
                let (s, c) = 25f32.to_radians().sin_cos();
                let [x, y, z] = pos;
                let physical = match axis {
                    0 => [x, c * y + s * z, -s * y + c * z],
                    1 => [c * x - s * z, y, s * x + c * z],
                    _ => [c * x + s * y, -s * x + c * y, z],
                };
                let mut reference = engine(&set, layout, false);
                source(&mut reference, 1, physical, &input);
                let mut equivalent = vec![0.; n * 2];
                reference.render_into(&mut equivalent, 2);
                let held_error = relative(
                    &moved[10 * BLOCK * 2..14 * BLOCK * 2],
                    &equivalent[10 * BLOCK * 2..14 * BLOCK * 2],
                );
                assert!(
                    held_error < 2e-4,
                    "head transform differs from world-fixed source axis={axis} region={region}: {held_error}"
                );
                let first = moved
                    .chunks_exact(2)
                    .zip(baseline.chunks_exact(2))
                    .position(|(a, b)| a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1e-8));
                let turn_metrics = stereo_metrics(&moved[10 * BLOCK * 2..14 * BLOCK * 2]);
                let reference_metrics = stereo_metrics(&baseline[10 * BLOCK * 2..14 * BLOCK * 2]);
                let returned = relative(&moved[20 * BLOCK * 2..], &baseline[20 * BLOCK * 2..]);
                assert!(
                    returned < 2e-4,
                    "return retains filter axis={axis} region={region}: {returned}"
                );
                // A source exactly on the axis is rotationally invariant.
                if let Some(first) = first {
                    assert!(
                        (6 * BLOCK..10 * BLOCK).contains(&first),
                        "late/early native pose response {first}"
                    );
                }
                rows.push(json!({"layout":layout.as_str(),"region":region,"axis":axis,"commandFrame":6*BLOCK,
                    "firstChangedOutputFrame":first,"returnRelativeError":returned,"heldDirectionRelativeError":held_error,"trace":trace,
                    "before":reference_metrics,"heldTurn":turn_metrics}));
            }
        }
    }
    write(
        "pose.json",
        json!({"scope":"18 native engine synthetic-noise cases, two layouts, three source regions, yaw/pitch/roll; pending acceptance forced with simulated clock age. Actual applied ContinuousSource route inspected separately from pending route; output compared sample-wise. No JS. No sensor/device latency claim. Programme balance/front-common disabled to isolate pose.","cases":rows}),
    );
}

#[test]
#[ignore = "offline measured-HRIR early/late/correlation ablations; explicit output directory"]
fn spatial_field_components_and_correlated_sources() {
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap();
    let n = 32 * BLOCK;
    let x = noise(n, 123457);
    let y = noise(n, 456791);
    let mut rows = vec![];
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        for (region, positions) in [
            ("front", [[-0.5, 0.8660254, 0.], [0.5, 0.8660254, 0.]]),
            ("rear", [[-0.5, -0.8660254, 0.], [0.5, -0.8660254, 0.]]),
            (
                "upper",
                [
                    [-0.3535534, 0.6123724, 0.7071068],
                    [0.3535534, 0.6123724, 0.7071068],
                ],
            ),
        ] {
            for relation in ["same", "uncorrelated", "opposite"] {
                for head in [-25., 0., 25.] {
                    let second: Vec<_> = x
                        .iter()
                        .zip(&y)
                        .map(|(&a, &b)| match relation {
                            "same" => a,
                            "opposite" => -a,
                            _ => b,
                        })
                        .collect();
                    let mut outputs = vec![];
                    for mode in ["dry", "residual", "early", "default"] {
                        let hrtf = if mode == "dry" {
                            set.diagnostic_without_spatial_residual()
                        } else {
                            set.clone()
                        };
                        // Keep every shared enhancement control identical;
                        // only the explicitly isolated field components differ.
                        let mut e = engine(&hrtf, layout, true);
                        e.head_pose = Some(quaternion(2, head));
                        if mode == "dry" || mode == "residual" {
                            e.bus_renderer
                                .as_mut()
                                .unwrap()
                                .bypass_presentation_for_diagnostics();
                        }
                        if mode == "early" {
                            e.bus_renderer
                                .as_mut()
                                .unwrap()
                                .isolate_presentation_for_audit(true, false);
                        }
                        source(&mut e, 1, positions[0], &x);
                        source(&mut e, 2, positions[1], &second);
                        let mut out = vec![0.; n * 2];
                        e.render_into(&mut out, 2);
                        assert!(out.iter().all(|x| x.is_finite()));
                        assert!(
                            e.peak_guard.diagnostic_gain() > 0.9999,
                            "lower input to keep guard inactive"
                        );
                        let trimmed = &out[12 * BLOCK * 2..];
                        rows.push(json!({"layout":layout.as_str(),"region":region,"relation":relation,"yaw":head,
                            "mode":mode,"metrics":stereo_metrics(trimmed),"guardGain":e.peak_guard.diagnostic_gain(),
                            "auxiliaryWeights":[e.sources["obj:1"].auxiliary_weight,e.sources["obj:2"].auxiliary_weight],
                            "firstNonzeroFrame":out.chunks_exact(2).position(|p|p.iter().any(|v|v.abs()>1e-9))}));
                        outputs.push(out);
                    }
                    // Isolate actual added paths in the PCM, not independent
                    // measurements normalized to different per-mode gains.
                    let early: Vec<_> = outputs[2]
                        .iter()
                        .zip(&outputs[1])
                        .map(|(a, b)| a - b)
                        .collect();
                    let late: Vec<_> = outputs[3]
                        .iter()
                        .zip(&outputs[2])
                        .map(|(a, b)| a - b)
                        .collect();
                    if region == "front" || relation == "opposite" {
                        assert!(
                            energy(&late) < 1e-18,
                            "protected front or identical full-diffuse opposite sends leaked"
                        );
                    } else {
                        assert!(
                            energy(&late) > 1e-8,
                            "fixture did not exercise the real late send"
                        );
                    }
                    rows.push(json!({"layout":layout.as_str(),"region":region,"relation":relation,"yaw":head,
                        "mode":"early-change","metrics":stereo_metrics(&early[12*BLOCK*2..])}));
                    rows.push(json!({"layout":layout.as_str(),"region":region,"relation":relation,"yaw":head,
                        "mode":"late-only","metrics":stereo_metrics(&late[12*BLOCK*2..])}));
                }
            }
        }
    }
    write(
        "field.json",
        json!({"scope":"324 native measured-HRIR synthetic scene metrics (216 renders plus 108 differences): two layouts, front/rear/upper source pairs, same/independent/opposite signals, -25/0/25deg yaw. Fixed identical input gain, inactive protection, programme balance/front-common disabled. Dry, dry+residual, protected early and default; differences isolate changed early path and late field. Does not certify perception or metric source distance.","cases":rows}),
    );
}
