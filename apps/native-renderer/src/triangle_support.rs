//! Explicit experimental asset support, loaded once; never enabled by count.
use crate::hrtf::StereoIr;
use serde::Deserialize;
use std::{path::Path, sync::Arc};

#[derive(Deserialize)]
struct Point {
    azimuth: f64,
    elevation: f64,
}
#[derive(Clone, Deserialize)]
struct Face {
    indices: [usize; 3],
    inverse: [[f64; 3]; 3],
}
#[derive(Deserialize)]
struct Data {
    positions: Vec<Point>,
    faces: Vec<Face>,
}
pub(crate) struct TriangleSupport {
    faces: Vec<Face>,
    directions: Vec<[f64; 3]>,
    mirrors: Vec<usize>,
    // Geometry only, constructed with the asset. No audio, previous-pose
    // state, or direction-result cache is retained by the search.
    neighbours: Option<Vec<[usize; 3]>>,
    octant_seeds: [usize; 8],
}
fn unit(a: f64, e: f64) -> [f64; 3] {
    let (a, e) = (a.to_radians(), e.to_radians());
    [-a.sin() * e.cos(), a.cos() * e.cos(), e.sin()]
}
impl TriangleSupport {
    pub(crate) fn load(path: &Path, irs: &[StereoIr]) -> Result<Arc<Self>, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err("Triangle support file too large".into());
        }
        let data: Data = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if data.positions.len() != irs.len() || data.faces.is_empty() || data.faces.len() > 8192 {
            return Err("Invalid triangle dimensions".into());
        }
        let mut directions = Vec::new();
        for (p, ir) in data.positions.iter().zip(irs) {
            if !p.azimuth.is_finite()
                || !p.elevation.is_finite()
                || (p.azimuth - ir.azimuth).abs() > 1e-9
                || (p.elevation - ir.elevation).abs() > 1e-9
            {
                return Err("Triangle support direction mismatch".into());
            }
            directions.push(unit(p.azimuth, p.elevation));
        }
        for face in &data.faces {
            if face.indices.iter().any(|i| *i >= irs.len())
                || face.inverse.iter().flatten().any(|v| !v.is_finite())
            {
                return Err("Invalid triangle face".into());
            }
            for i in 0..3 {
                for j in 0..3 {
                    let value: f64 = face.inverse[i]
                        .iter()
                        .zip(directions[face.indices[j]])
                        .map(|(a, b)| a * b)
                        .sum();
                    if !value.is_finite()
                        || (value - if i == j { 1.0 } else { 0.0 }).abs() > 1e-7
                    {
                        return Err("Triangle inverse mismatch".into());
                    }
                }
            }
        }
        let mirrors = directions
            .iter()
            .map(|p| {
                directions
                    .iter()
                    .position(|q| {
                        (q[0] + p[0]).abs() < 1e-9
                            && (q[1] - p[1]).abs() < 1e-9
                            && (q[2] - p[2]).abs() < 1e-9
                    })
                    .ok_or_else(|| "Triangle support lacks mirror".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut support = Self {
            faces: data.faces,
            directions,
            mirrors,
            neighbours: None,
            octant_seeds: [0; 8],
        };
        support.prepare_walk();
        // Fail at load, not playback, for a visibly incomplete sphere.
        for el in (-90..=90).step_by(15) {
            for az in (-180..180).step_by(15) {
                if support.solve(unit(az as f64, el as f64)).is_none() {
                    return Err("Triangle hull has uncovered directions".into());
                }
            }
        }
        Ok(Arc::new(support))
    }
    fn prepare_walk(&mut self) {
        // Only a closed convex mesh has the separating-edge property needed
        // for a walk. Other previously accepted assets keep the linear search.
        let mut links = vec![[usize::MAX; 3]; self.faces.len()];
        let mut edges: std::collections::HashMap<(usize, usize), (usize, usize)> =
            std::collections::HashMap::new();
        for (index, face) in self.faces.iter().enumerate() {
            // Retain the loader's historical tolerance for compatibility,
            // but walk only matrices precise enough to locate shared edges.
            for row in 0..3 {
                for vertex in 0..3 {
                    let value: f64 = face.inverse[row]
                        .iter()
                        .zip(self.directions[face.indices[vertex]])
                        .map(|(a, b)| a * b)
                        .sum();
                    if !value.is_finite()
                        || (value - if row == vertex { 1. } else { 0. }).abs() > 1e-12
                    {
                        return;
                    }
                }
            }
            let plane: [f64; 3] =
                std::array::from_fn(|j| face.inverse.iter().map(|row| row[j]).sum());
            if !plane.iter().all(|value| value.is_finite())
                || self.directions.iter().any(|p| {
                    let projection: f64 = plane.iter().zip(p).map(|(a, b)| a * b).sum();
                    !projection.is_finite() || projection > 1. + 1e-8
                })
            {
                return;
            }
            for opposite in 0..3 {
                let (a, b) = (
                    face.indices[(opposite + 1) % 3],
                    face.indices[(opposite + 2) % 3],
                );
                let key = (a.min(b), a.max(b));
                if let Some(&(other, slot)) = edges.get(&key) {
                    if links[other][slot] != usize::MAX {
                        return;
                    }
                    links[index][opposite] = other;
                    links[other][slot] = index;
                } else {
                    edges.insert(key, (index, opposite));
                }
            }
        }
        if links.iter().flatten().any(|&i| i == usize::MAX) {
            return;
        }
        for octant in 0..8 {
            let ray = std::array::from_fn(|axis| {
                if octant & (1 << axis) == 0 {
                    -1. / 3f64.sqrt()
                } else {
                    1. / 3f64.sqrt()
                }
            });
            let Some((indices, _)) = self.solve_linear(ray) else {
                return;
            };
            self.octant_seeds[octant] = self
                .faces
                .iter()
                .position(|f| f.indices == indices)
                .expect("face returned by linear search");
        }
        self.neighbours = Some(links);
    }
    fn solve(&self, u: [f64; 3]) -> Option<([usize; 3], [f64; 3])> {
        if let Some(links) = &self.neighbours {
            let octant = usize::from(u[0] >= 0.)
                | usize::from(u[1] >= 0.) << 1
                | usize::from(u[2] >= 0.) << 2;
            let mut index = self.octant_seeds[octant];
            let mut previous = usize::MAX;
            for _ in 0..64 {
                let face = &self.faces[index];
                let mut w: [f64; 3] = std::array::from_fn(|i| {
                    face.inverse[i].iter().zip(u).map(|(a, b)| a * b).sum()
                });
                if w.iter().all(|v| *v >= -1e-9) {
                    // An edge can belong to several faces. Preserve the
                    // original first-face convention, including its rounding.
                    if w.iter().enumerate().any(|(i, v)| {
                        *v <= 1e-8 * face.inverse[i].iter().map(|a| a * a).sum::<f64>().sqrt()
                    }) {
                        break;
                    }
                    let sum: f64 = w.iter().sum();
                    if sum <= 0. {
                        break;
                    }
                    for v in &mut w {
                        *v /= sum;
                    }
                    return Some((face.indices, w));
                }
                let opposite = (0..3).min_by(|&a, &b| w[a].total_cmp(&w[b])).unwrap();
                let next = links[index][opposite];
                if next == previous {
                    break;
                }
                previous = index;
                index = next;
            }
        }
        self.solve_linear(u)
    }
    fn solve_linear(&self, u: [f64; 3]) -> Option<([usize; 3], [f64; 3])> {
        for face in &self.faces {
            let mut w: [f64; 3] =
                std::array::from_fn(|i| face.inverse[i].iter().zip(u).map(|(a, b)| a * b).sum());
            if w.iter().all(|v| *v >= -1e-9) {
                for v in &mut w {
                    *v = v.max(0.0);
                }
                let sum: f64 = w.iter().sum();
                if sum <= 0.0 {
                    continue;
                }
                for v in &mut w {
                    *v /= sum;
                }
                return Some((face.indices, w));
            }
        }
        None
    }
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    pub(crate) fn linear_control(&self) -> Arc<Self> {
        Arc::new(Self {
            faces: self.faces.clone(),
            directions: self.directions.clone(),
            mirrors: self.mirrors.clone(),
            neighbours: None,
            octant_seeds: [0; 8],
        })
    }
    pub(crate) fn weights(&self, u: [f64; 3]) -> Option<Vec<(usize, f64)>> {
        if let Some(i) = self
            .directions
            .iter()
            .position(|p| p.iter().zip(u).map(|(a, b)| (a - b).powi(2)).sum::<f64>() < 1e-18)
        {
            return Some(vec![(i, 1.0)]);
        }
        let (a, wa) = self.solve(u)?;
        let (b, wb) = self.solve([-u[0], u[1], u[2]])?;
        let mut result: Vec<(usize, f64)> = Vec::with_capacity(6);
        for (i, w) in a
            .into_iter()
            .zip(wa)
            .chain(b.map(|i| self.mirrors[i]).into_iter().zip(wb))
        {
            if w <= 2e-12 {
                continue;
            }
            if let Some(r) = result.iter_mut().find(|r| r.0 == i) {
                r.1 += w * 0.5;
            } else {
                result.push((i, w * 0.5));
            }
        }
        result.sort_by_key(|r| r.0);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn apple() -> Arc<TriangleSupport> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense");
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("hrtf-set.json")).unwrap()).unwrap();
        let irs: Vec<_> = data["positions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| StereoIr {
                azimuth: p["azimuth"].as_f64().unwrap(),
                elevation: p["elevation"].as_f64().unwrap(),
                dry: vec![],
                wet: vec![],
            })
            .collect();
        TriangleSupport::load(&root.join("triangle-grid.json"), &irs).unwrap()
    }
    fn rays(n: usize) -> Vec<[f64; 3]> {
        let mut seed = 0x7532461u32;
        (0..n)
            .map(|_| {
                let mut v = [0.; 3];
                for x in &mut v {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    *x = seed as f64 / u32::MAX as f64 * 2. - 1.;
                }
                let norm = v.iter().map(|x| x * x).sum::<f64>().sqrt();
                v.map(|x| x / norm)
            })
            .collect()
    }
    #[test]
    fn convex_walk_matches_linear_search_bit_for_bit() {
        let support = apple();
        assert!(
            support.neighbours.is_some(),
            "actual profile must exercise convex walk"
        );
        let control = support.linear_control();
        let mut targets = rays(12000);
        targets.extend(support.directions.iter().copied());
        for az in [-180., -90., 0., 90., 180.] {
            for el in [-90., -60., -30., 0., 30., 60., 90.] {
                for delta in [-1e-7, -1e-10, 0., 1e-10, 1e-7] {
                    targets.push(unit(az + delta, el));
                    targets.push(unit(az, el + delta));
                }
            }
        }
        for el in (-89..90).step_by(3) {
            for az in (-179..180).step_by(3) {
                targets.push(unit(az as f64, el as f64));
            }
        }
        for u in &targets {
            assert_eq!(
                support.solve(*u),
                support.solve_linear(*u),
                "face or rounding changed for {u:?}"
            );
            assert_eq!(
                support.weights(*u),
                control.weights(*u),
                "mirrored weights changed for {u:?}"
            );
        }
        eprintln!("convex walk exact parity: {} rays", targets.len());
    }
    #[test]
    fn incomplete_adjacency_retains_linear_fallback() {
        let original = apple();
        let mut support = TriangleSupport {
            faces: original.faces[..original.faces.len() - 1].to_vec(),
            directions: original.directions.clone(),
            mirrors: original.mirrors.clone(),
            neighbours: None,
            octant_seeds: [0; 8],
        };
        support.prepare_walk();
        assert!(support.neighbours.is_none());
        for u in rays(100) {
            assert_eq!(support.solve(u), support.solve_linear(u));
        }
    }
    #[test]
    #[ignore = "optimized native geometry benchmark; no device timing claim"]
    fn benchmark_convex_walk() {
        use std::{hint::black_box, time::Instant};
        let started = Instant::now();
        let support = apple();
        let load_ms = started.elapsed().as_secs_f64() * 1000.;
        let control = support.linear_control();
        let targets = rays(20000);
        let mut runs = vec![];
        for round in 0..5 {
            let mut times = [0.; 2];
            for mode in if round % 2 == 0 { [0, 1] } else { [1, 0] } {
                let selected = if mode == 0 { &support } else { &control };
                let start = Instant::now();
                let mut checksum = 0.;
                for &u in &targets {
                    for (i, w) in selected.weights(black_box(u)).unwrap() {
                        checksum += w * (i + 1) as f64;
                    }
                }
                black_box(checksum);
                times[mode] = start.elapsed().as_secs_f64() * 1000.;
            }
            runs.push(times);
        }
        let mut fast: Vec<_> = runs.iter().map(|r| r[0]).collect();
        fast.sort_by(f64::total_cmp);
        let mut linear: Vec<_> = runs.iter().map(|r| r[1]).collect();
        linear.sort_by(f64::total_cmp);
        let result = serde_json::json!({"scope":"Optimized host Rust actual weights(), identical rays and scalar math, five alternating-order rounds; not iOS device or whole renderer timing",
            "raysPerRound":targets.len(),"medianWalkMs":fast[2],"medianLinearMs":linear[2],"speedRatio":linear[2]/fast[2],
            "loadAndValidationMs":load_ms,"geometryIndexBytes":support.neighbours.as_ref().unwrap().len()*3*std::mem::size_of::<usize>()+64,"runs":runs});
        if let Ok(path) = std::env::var("SDA_TRIANGLE_BENCH_REPORT") {
            std::fs::write(path, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
        }
        eprintln!("{result}");
    }
    #[test]
    fn packaged_combined_grid_preserves_anchors_and_mirrored_weights() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/ios-experiments/fullheight-combined/hrtf-dense");
        let data: serde_json::Value =
            serde_json::from_slice(&std::fs::read(root.join("hrtf-set.json")).unwrap()).unwrap();
        let irs: Vec<_> = data["positions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| StereoIr {
                azimuth: p["azimuth"].as_f64().unwrap(),
                elevation: p["elevation"].as_f64().unwrap(),
                dry: vec![],
                wet: vec![],
            })
            .collect();
        let support = TriangleSupport::load(&root.join("triangle-grid.json"), &irs).unwrap();
        for (i, ir) in irs.iter().enumerate() {
            assert_eq!(
                support.weights(unit(ir.azimuth, ir.elevation)).unwrap(),
                vec![(i, 1.0)]
            );
        }
        for el in (-75..=75).step_by(15) {
            for az in (-175..180).step_by(10) {
                let a = support.weights(unit(az as f64, el as f64)).unwrap();
                let b = support.weights(unit(-az as f64, el as f64)).unwrap();
                assert!((a.iter().map(|x| x.1).sum::<f64>() - 1.0).abs() < 1e-9);
                for (i, w) in a {
                    let other = b
                        .iter()
                        .find(|x| x.0 == support.mirrors[i])
                        .map_or(0.0, |x| x.1);
                    assert!((w - other).abs() < 1e-8);
                }
            }
        }
        let mut wrong = irs.clone();
        wrong[0].azimuth += 1.0;
        assert!(TriangleSupport::load(&root.join("triangle-grid.json"), &wrong).is_err());
    }
}
