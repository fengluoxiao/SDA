//! Experimental normalized source footprint and decorrelated diffuse component.
//! Width/height map to at most 120 degrees; depth is a normalized local extent,
//! not metres. No semantic source separation and no added room reverberation.
use crate::{adm_zone, spatial, vbap};
#[derive(Clone, Copy, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub width: f32,
    pub diffusion: f32,
}
impl Settings {
    pub fn valid(&self) -> bool {
        [self.width, self.diffusion]
            .iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
    }
}
/// Independent authored dimensions for the spatial-balance presentation.
/// The blend retains a narrow centre at small extents without collapsing height
/// and depth into the scalar spread used by the legacy routing path.
pub(crate) fn presentation_angles(size: [f32;3], spread:f32, horizontal:bool, settings:Settings, enhanced:bool)->[f32;3] {
    let bounded=|v:f32| if v.is_finite(){v.clamp(0.0,1.0)}else{0.0};
    let curve=|v:f32| {let v=bounded(v);(0.7*v*v+0.3*v)*120.0};
    if enhanced {
        // Formats with scalar spread but no independent dimensions retain it.
        let scalar_only=size.iter().all(|&v|v==0.0);
        let authored_width=if scalar_only{spread}else{size[0]};
        let authored_height=if scalar_only{spread}else{size[2]};
        let width=if settings.enabled{authored_width.max(settings.width)}else{authored_width};
        [curve(width),if horizontal{0.0}else{curve(authored_height)},bounded(size[1])]
    } else {
        let w=if settings.enabled{size[0].max(settings.width)}else{spread};
        let h=if settings.enabled{size[2]}else{spread};
        [w*w*120.0,if horizontal{0.0}else{h*h*120.0},if settings.enabled{size[1]}else{0.0}]
    }
}
pub fn route(
    solver: &vbap::VbapSolver,
    position: [f32; 3],
    head: Option<[f32; 4]>,
    size: [f32; 3],
    horizontal: bool,
    zones: &[adm_zone::Zone],
    settings: Settings,
) -> [f32; vbap::MAX_BUS_COUNT] {
    let width = size[0].max(settings.width).clamp(0.0, 1.0) * 120.0;
    let height = if horizontal {
        0.0
    } else {
        size[2].clamp(0.0, 1.0) * 120.0
    };
    let depth = size[1].clamp(0.0, 1.0);
    if width == 0.0 && height == 0.0 {
        let p = spatial::head_relative_adm(position, head);
        let mut out = if horizontal {
            solver.pan_horizontal(p, 0.0)
        } else {
            solver.pan(p, 0.0)
        };
        adm_zone::apply(&mut out, solver, zones);
        return out;
    }
    let mut energy = [0.0; vbap::MAX_BUS_COUNT];
    // Symmetric quadrature around the authored centre. Mix power, not coherent
    // copies of multiple sample points; a single dry signal reaches each bus.
    for (da, de, radial, weight) in [
        (0.0, 0.0, 1.0, 1.0 / 3.0),
        (-0.5, 0.0, 1.0, 1.0 / 12.0),
        (0.5, 0.0, 1.0, 1.0 / 12.0),
        (0.0, -0.5, 1.0, 1.0 / 12.0),
        (0.0, 0.5, 1.0, 1.0 / 12.0),
        (-0.5, 0.0, 1.0 - depth * 0.5, 1.0 / 12.0),
        (0.5, 0.0, 1.0 - depth * 0.5, 1.0 / 12.0),
        (-0.5, 0.0, 1.0 + depth * 0.5, 1.0 / 12.0),
        (0.5, 0.0, 1.0 + depth * 0.5, 1.0 / 12.0),
    ] {
        // Depth adjusts apparent angular footprint, without inventing attenuation.
        let p = spatial::head_relative_adm(
            spatial::footprint_direction(
                position,
                da * width / radial.max(0.5),
                de * height / radial.max(0.5),
            ),
            head,
        );
        let gains = if horizontal {
            solver.pan_horizontal(p, 0.0)
        } else {
            solver.pan(p, 0.0)
        };
        for i in 0..solver.bus_count() {
            energy[i] += weight * gains[i] * gains[i];
        }
    }
    let mut out = energy.map(f32::sqrt);
    adm_zone::apply(&mut out, solver, zones);
    out
}
/// Deterministic spatialized velvet-noise kernels, one independent sparse FIR
/// per virtual speaker. Sixteen stratified random taps over 21.3 ms give each
/// bus unit energy without a common impulse or shared phase trajectory. This
/// replaces the former single allpass per bus, whose identical diffusion shape
/// could cohere when `route_diffuse` sent the same signal to every speaker.
const DIFFUSER_TAPS: usize = 16;
const DIFFUSER_WINDOW: usize = 1024;
const DIFFUSER_STRATUM: usize = (DIFFUSER_WINDOW - 1) / DIFFUSER_TAPS;

fn diffuser_taps(bus: usize) -> [(usize, f32); DIFFUSER_TAPS] {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64 ^ (bus as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    std::array::from_fn(|tap| {
        // Each virtual speaker takes one unique slot in every 64-sample
        // stratum. The odd permutation keeps buses distinct at every tap
        // index, while the deterministic hash varies position and sign.
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let jitter = ((state >> 32) as usize).wrapping_mul(0x9e37) % DIFFUSER_STRATUM;
        let position = 1
            + tap * DIFFUSER_STRATUM
            + (jitter + bus.wrapping_mul(17)) % DIFFUSER_STRATUM;
        let sign = if state & 1 == 0 { 1.0 } else { -1.0 };
        (position, sign / (DIFFUSER_TAPS as f32).sqrt())
    })
}

pub struct Diffuser {
    rings: Vec<Vec<f32>>,
    taps: Vec<[(usize, f32); DIFFUSER_TAPS]>,
    cursor: usize,
    remaining: usize,
}
impl Diffuser {
    pub(crate) fn reset(&mut self) {
        for ring in &mut self.rings {
            ring.fill(0.0);
        }
        self.cursor = 0;
        self.remaining = 0;
    }
    pub(crate) fn allocated_samples(&self) -> usize {
        self.rings.iter().map(Vec::len).sum()
    }
    pub fn new() -> Self {
        Self {
            rings: (0..vbap::MAX_BUS_COUNT)
                .map(|_| vec![0.0; DIFFUSER_WINDOW])
                .collect(),
            taps: (0..vbap::MAX_BUS_COUNT).map(diffuser_taps).collect(),
            cursor: 0,
            remaining: 0,
        }
    }
    #[cfg(test)]
    pub fn process(&mut self, x: f32) -> [f32; vbap::MAX_BUS_COUNT] {
        self.process_inputs([x; vbap::MAX_BUS_COUNT])
    }
    pub fn process_inputs(&mut self, x: [f32; vbap::MAX_BUS_COUNT]) -> [f32; vbap::MAX_BUS_COUNT] {
        let active = self.remaining > 0 || x.iter().any(|sample| *sample != 0.0);
        if !active {
            return [0.0; vbap::MAX_BUS_COUNT];
        }
        let cursor = self.cursor;
        let mut output = [0.0; vbap::MAX_BUS_COUNT];
        for bus in 0..vbap::MAX_BUS_COUNT {
            output[bus] = self.rings[bus][cursor];
            self.rings[bus][cursor] = 0.0;
            let input = x[bus];
            if input != 0.0 {
                for &(delay, gain) in &self.taps[bus] {
                    let index = cursor + delay;
                    let index = if index >= DIFFUSER_WINDOW {
                        index - DIFFUSER_WINDOW
                    } else {
                        index
                    };
                    self.rings[bus][index] += input * gain;
                }
            }
        }
        self.cursor = if cursor + 1 == DIFFUSER_WINDOW {
            0
        } else {
            cursor + 1
        };
        if x.iter().any(|sample| *sample != 0.0) {
            self.remaining = DIFFUSER_WINDOW;
        } else {
            self.remaining -= 1;
        }
        output
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diffuser_zero_skip_and_finite_tail_are_exact() {
        let mut diffuser = Diffuser::new();
        for _ in 0..7000 {
            assert_eq!(diffuser.process(0.0), [0.0; vbap::MAX_BUS_COUNT]);
        }
        assert_eq!(diffuser.process(0.25), [0.0; vbap::MAX_BUS_COUNT]);
        let mut tail_energy = 0.0;
        for _ in 1..DIFFUSER_WINDOW {
            let output = diffuser.process(0.0);
            tail_energy += output.iter().map(|sample| sample * sample).sum::<f32>();
        }
        assert!((tail_energy - vbap::MAX_BUS_COUNT as f32 * 0.0625).abs() < 1e-4);
        assert_eq!(diffuser.process(0.0), [0.0; vbap::MAX_BUS_COUNT]);
    }
    #[test]
    #[ignore = "offline performance measurement"]
    fn benchmark_extent_128_sources() {
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby9_1_6);
        let settings = Settings {
            enabled: true,
            width: 0.5,
            diffusion: 0.25,
        };
        let mut filter = Diffuser::new();
        let start = std::time::Instant::now();
        let mut checksum = 0.0;
        for i in 0..4800 {
            let mut input = [0.0; vbap::MAX_BUS_COUNT];
            for j in 0..128 {
                for x in &mut input {
                    *x += std::hint::black_box(0.01);
                }
                if i % 512 == 0 {
                    let angle = (i + j) as f32 * 0.013;
                    std::hint::black_box(route(
                        &solver,
                        [angle.sin(), angle.cos(), 0.5],
                        None,
                        [0.5; 3],
                        false,
                        &[],
                        settings,
                    ));
                }
            }
            checksum += filter.process_inputs(input)[0];
        }
        eprintln!(
            "128 moving sources extent/diffusion overhead per 100ms: {:.2}ms checksum={checksum}",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    #[test]
    fn extent_preserves_zero_and_width_height_are_distinct() {
        let solver = vbap::VbapSolver::new();
        let settings = Settings {
            enabled: true,
            ..Default::default()
        };
        let point = route(
            &solver,
            [0.0, 1.0, 0.0],
            None,
            [0.0; 3],
            false,
            &[],
            settings,
        );
        let original = solver.pan([0.0, 1.0, 0.0], 0.0);
        for i in 0..solver.bus_count() {
            assert!((point[i] - original[i]).abs() < 1e-6);
        }
        let wide = route(
            &solver,
            [0.0, 1.0, 0.0],
            None,
            [0.8, 0.0, 0.0],
            false,
            &[],
            settings,
        );
        let tall = route(
            &solver,
            [0.0, 1.0, 0.0],
            None,
            [0.0, 0.0, 0.8],
            false,
            &[],
            settings,
        );
        assert_ne!(wide, tall);
        for gains in [point, wide, tall] {
            assert!((gains.iter().map(|g| g * g).sum::<f32>() - 1.0).abs() < 1e-5);
        }
        assert!(wide[0] > 0.0 && wide[1] > 0.0);
        assert!((wide[0] - wide[1]).abs() < 1e-5);
    }
    #[test]
    fn diffuser_is_energy_preserving_and_channels_differ() {
        let mut d = Diffuser::new();
        let mut energy = [0.0; vbap::MAX_BUS_COUNT];
        let mut cross = 0.0;
        for i in 0..48000 {
            let out = d.process(if i == 0 { 1.0 } else { 0.0 });
            for b in 0..energy.len() {
                assert!(out[b].is_finite());
                energy[b] += out[b] * out[b];
            }
            cross += out[0] * out[1];
        }
        assert!(energy.iter().all(|e| (e - 1.0).abs() < 1e-5));
        assert!(cross.abs() < 0.3);
    }
    #[test]
    fn shared_diffusion_matches_independent_linear_sources() {
        let mut a = Diffuser::new();
        let mut b = Diffuser::new();
        let mut combined = Diffuser::new();
        for i in 0..4800 {
            let x = (i as f32 * 0.173).sin() * 0.1;
            let y = (i as f32 * 0.217).cos() * 0.05;
            let one = a.process(x);
            let two = b.process(y);
            let sum = combined.process(x + y);
            for bus in 0..vbap::MAX_BUS_COUNT {
                assert!((one[bus] + two[bus] - sum[bus]).abs() < 2e-7);
            }
        }
    }
    #[test]
    fn extent_changes_actual_pcm_and_zero_matches_bypass() {
        let render = |settings: Settings, direct: bool| {
            let mut e = crate::Engine::new(48000, 2);
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../web/public/hrtf/hrtf-set.json");
            e.replace_hrtf(
                crate::hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(),
                0.0,
            )
            .unwrap();
            e.source_extent = settings;
            e.paused = false;
            e.output_active = true;
            let mut source = crate::Source {
                kind: crate::SourceKind::Object,
                position: [0.0, 1.0, 0.0],
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            let mut seed = 1u32;
            let samples: Vec<f32> = (0..24000)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    ((seed >> 8) as f32 / 16777216.0 - 0.5) * 0.01
                })
                .collect();
            source.samples.write(0, 0, &samples);
            e.sources.insert("obj:test".into(), source);
            e.route_source_now("obj:test", 0).unwrap();
            e.set_direct_objects(direct).unwrap();
            let mut out = vec![0.0; 48000];
            e.render_into(&mut out, 2);
            assert!(out.iter().all(|x| x.is_finite()));
            out
        };
        for direct in [false, true] {
            let bypass = render(Settings::default(), direct);
            let point = render(
                Settings {
                    enabled: true,
                    ..Default::default()
                },
                direct,
            );
            assert_eq!(bypass, point, "zero extent/diffusion must be exact bypass");
            let spread = render(
                Settings {
                    enabled: true,
                    width: 0.5,
                    diffusion: 0.25,
                },
                direct,
            );
            let energy: f32 = point[24000..].iter().map(|x| x * x).sum();
            let changed: f32 = spread[24000..]
                .iter()
                .zip(&point[24000..])
                .map(|(a, b)| (a - b) * (a - b))
                .sum();
            let output_energy: f32 = spread[24000..].iter().map(|x| x * x).sum();
            assert!(changed / energy > 0.01);
            assert!((0.1..10.0).contains(&(output_energy / energy)));
            eprintln!(
                "extent PCM direct={direct} energy_ratio={:.3} difference_ratio={:.3}",
                output_energy / energy,
                changed / energy
            );
        }
    }
}
