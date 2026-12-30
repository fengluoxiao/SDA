//! Finite-distance binaural correction: geometric proximity cues below 1 kHz
//! plus a compact, measured KU100 full-band near-field residual bank.
//! ADM positions are normalized: metres_per_unit is an explicit user mapping.
#[derive(Clone, Copy, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub enabled: bool,
    pub metres_per_unit: f32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            metres_per_unit: 1.0,
        }
    }
}
impl Settings {
    pub fn valid(self) -> bool {
        self.metres_per_unit.is_finite() && (0.25..=4.0).contains(&self.metres_per_unit)
    }
}

/// Authoritative physical distance wins over the optional manual ADM mapping.
/// A missing/invalid distance never turns direction-only music into metres.
pub(crate) fn distance(
    position: [f32; 3],
    metres: Option<f32>,
    infinite: bool,
    settings: Settings,
) -> Option<f32> {
    if infinite {
        return None;
    }
    if let Some(r) = metres.filter(|r| r.is_finite() && *r > 0.0) {
        return Some(r);
    }
    if !settings.enabled || !settings.valid() || !position.iter().all(|v| v.is_finite()) {
        return None;
    }
    let radius = position
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>()
        .sqrt();
    (radius > 1e-6).then_some((radius * f64::from(settings.metres_per_unit)) as f32)
}

/// Room attenuation uses the same metres as the binaural correction, including
/// an explicit codec distance when a manual coordinate mapping is also enabled.
/// This is a bounded room policy, not a measured room's distance response.
pub(crate) fn reflection_gain(
    position: [f32; 3],
    metres: Option<f32>,
    infinite: bool,
    settings: Settings,
) -> f32 {
    distance(position, metres, infinite, settings)
        .map_or(1.0, |r| 0.25 + 0.75 * r.clamp(0.20, 1.0))
}

fn legacy_gains(p: [f32; 3], settings: Settings) -> [f32; 2] {
    let norm = p.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm < 1e-6 {
        return [1.0; 2];
    }
    let r = (norm * settings.metres_per_unit).max(0.20);
    if r >= 1.0 {
        return [1.0; 2];
    }
    let fade = ((1.0 - r) / 0.8).clamp(0.0, 1.0);
    let lateral = p[0] / norm;
    let ear_gain = |ear: f32| {
        let near = (r * r + ear * ear - 2.0 * r * ear * lateral).sqrt();
        let reference = (1.0 + ear * ear - 2.0 * ear * lateral).sqrt();
        r * reference / near
    };
    let g = [ear_gain(-0.0875), ear_gain(0.0875)];
    let scale = (2.0 / (g[0] * g[0] + g[1] * g[1])).sqrt();
    let shelf = 1.0 + 0.8 * fade;
    g.map(|ear| 1.0 + ((ear * scale) * shelf - 1.0) * fade)
}

/// Relative spherical-spreading ear gains referenced to the same direction at
/// one ADM unit. Unity mean-square gain avoids adding a global inverse-distance
/// volume law (the engine's distance gain owns loudness); this layer supplies
/// the timbral near-field cues — bass build-up and interaural shading — that
/// make "approaching" audible beyond raw level. The effect fades in below one
/// unit and stays transparent on the unit sphere and beyond.
pub fn gains(position: [f32; 3], head: Option<[f32; 4]>, settings: Settings) -> [f32; 2] {
    if !settings.enabled || !settings.valid() || !position.iter().all(|x| x.is_finite()) {
        return [1.0; 2];
    }
    let p = crate::spatial::head_relative_adm(position, head);
    legacy_gains(p, settings)
}

/// Complete per-frame near-field target. `gain` keeps the established low-band
/// geometry; the private direction/radius pair selects the measured full-band
/// residual FIR in [`Filter`]. Values created with [`Target::from_gains`]
/// preserve the legacy gain-only contract used by authored scenes and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Target {
    pub gain: [f32; 2],
    direction: Option<[f32; 3]>,
    radius: f32,
}
impl Target {
    pub const fn identity() -> Self {
        Self {
            gain: [1.0; 2],
            direction: None,
            radius: 1.0,
        }
    }
    pub const fn from_gains(gain: [f32; 2]) -> Self {
        Self {
            gain,
            direction: None,
            radius: 1.0,
        }
    }
}
impl Default for Target {
    fn default() -> Self {
        Self::identity()
    }
}

pub fn target(position: [f32; 3], head: Option<[f32; 4]>, settings: Settings) -> Target {
    if !settings.enabled || !settings.valid() || !position.iter().all(|x| x.is_finite()) {
        return Target::identity();
    }
    let p = crate::spatial::head_relative_adm(position, head);
    let norm = p.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm < 1e-6 {
        return Target::identity();
    }
    let gain = legacy_gains(p, settings);
    let radius = norm * settings.metres_per_unit;
    if radius >= 1.0 {
        return Target::identity();
    }
    Target {
        gain,
        direction: Some(p.map(|axis| axis / norm)),
        radius,
    }
}

const BANK: &[u8] = include_bytes!("../assets/near-field/ku100-nf-residual-v1.f32");
const BANK_MAGIC: &[u8; 8] = b"SDAKNF01";
const BANK_DIRECTIONS: usize = 642;
const BANK_TAPS: usize = 32;
const BANK_DISTANCES: usize = 2;
const BANK_HEADER: usize = 8 + 3 * 4 + BANK_DISTANCES * 4;
const BANK_DIRECTIONS_BYTES: usize = BANK_DIRECTIONS * 3 * 4;
const BANK_TAPS_OFFSET: usize = BANK_HEADER + BANK_DIRECTIONS_BYTES;
const BANK_EXPECTED_BYTES: usize =
    BANK_TAPS_OFFSET + BANK_DIRECTIONS * BANK_DISTANCES * 2 * BANK_TAPS * 4;

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
fn read_f32(bytes: &[u8], offset: usize) -> f32 {
    f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

mod bank {
    use super::*;

    fn measured_direction(index: usize) -> [f32; 3] {
        let offset = BANK_HEADER + index * 12;
        [
            read_f32(BANK, offset),
            read_f32(BANK, offset + 4),
            read_f32(BANK, offset + 8),
        ]
    }

    fn measured_tap(index: usize, layer: usize, ear: usize, tap_index: usize) -> f32 {
        let offset = BANK_TAPS_OFFSET
            + ((((index * BANK_DISTANCES + layer) * 2 + ear) * BANK_TAPS + tap_index) * 4);
        read_f32(BANK, offset)
    }

    /// Interpolate the nearest three measured directions and adjacent distance
    /// layers. The bank fades to exact zero at 1.0 m; below the measured 0.5 m
    /// limit it saturates at the 0.5 m layer instead of inventing a closer one.
    pub(super) fn coefficients(
        query_direction: [f32; 3],
        radius: f32,
        output: &mut [[f32; BANK_TAPS]; 2],
    ) -> bool {
        if !query_direction.iter().all(|v| v.is_finite())
            || !radius.is_finite()
            || radius >= 1.0
        {
            output.fill([0.0; BANK_TAPS]);
            return false;
        }
        let mut nearest = [(f32::INFINITY, 0usize); 3];
        for index in 0..BANK_DIRECTIONS {
            let measured = measured_direction(index);
            let distance = (1.0
                - query_direction[0] * measured[0]
                - query_direction[1] * measured[1]
                - query_direction[2] * measured[2])
                .max(0.0);
            if distance < nearest[2].0 {
                if distance < nearest[1].0 {
                    nearest[2] = nearest[1];
                    if distance < nearest[0].0 {
                        nearest[1] = nearest[0];
                        nearest[0] = (distance, index);
                    } else {
                        nearest[1] = (distance, index);
                    }
                } else {
                    nearest[2] = (distance, index);
                }
            }
        }
        let weights = nearest.map(|(distance, _)| 1.0 / (distance + 0.002).powi(2));
        let weight_sum = weights.iter().sum::<f32>();
        let (layer_a, layer_b, alpha) = if radius <= 0.5 {
            (0, 0, 0.0)
        } else if radius < 0.75 {
            (0, 1, (radius - 0.5) / 0.25)
        } else {
            (1, 1, (radius - 0.75) / 0.25)
        };
        for ear in 0..2 {
            for tap_index in 0..BANK_TAPS {
                let mut value = 0.0;
                for (weight, (_, index)) in weights.iter().zip(nearest) {
                    let a = measured_tap(index, layer_a, ear, tap_index);
                    let b = if layer_b == layer_a {
                        a
                    } else {
                        measured_tap(index, layer_b, ear, tap_index)
                    };
                    value += weight * (a + alpha * (b - a));
                }
                output[ear][tap_index] = if layer_a == 1 && radius >= 0.75 {
                    // Both measured layers are 0.75 m; fade this residual to
                    // exact identity at the 1.0 m reference.
                    value * (1.0 - alpha) / weight_sum
                } else {
                    value / weight_sum
                };
            }
        }
        true
    }
}

#[derive(Clone)]
struct Spectral {
    ring: [[f32; BANK_TAPS]; 2],
    cursor: usize,
    current: [[f32; BANK_TAPS]; 2],
    target: [[f32; BANK_TAPS]; 2],
    last_direction: Option<[f32; 3]>,
    last_radius: f32,
    slew_countdown: u8,
    slew_steps: u8,
    smoothing_remaining: u16,
    tail_remaining: u16,
}
impl Default for Spectral {
    fn default() -> Self {
        Self {
            ring: [[0.0; BANK_TAPS]; 2],
            cursor: 0,
            current: [[0.0; BANK_TAPS]; 2],
            target: [[0.0; BANK_TAPS]; 2],
            last_direction: None,
            last_radius: 0.0,
            slew_countdown: 0,
            slew_steps: 0,
            smoothing_remaining: 0,
            tail_remaining: 0,
        }
    }
}
impl Spectral {
    fn is_bypassed(&self) -> bool {
        self.smoothing_remaining == 0
            && self.tail_remaining == 0
            && self.current.iter().all(|ear| ear.iter().all(|tap| *tap == 0.0))
    }
    fn process(&mut self, input: [f32; 2], target: Target) -> [f32; 2] {
        let active = target.direction.is_some();
        if let Some(direction) = target.direction {
            let changed = self.last_direction.is_none_or(|last| {
                let dot = last[0] * direction[0] + last[1] * direction[1] + last[2] * direction[2];
                dot < 0.999_995 || (self.last_radius - target.radius).abs() > 0.005
            });
            if changed {
                bank::coefficients(direction, target.radius, &mut self.target);
                self.last_direction = Some(direction);
                self.last_radius = target.radius;
                self.slew_countdown = 0;
                self.slew_steps = 60;
            }
            self.smoothing_remaining = 960;
        } else {
            if self.last_direction.take().is_some() {
                self.target.fill([0.0; BANK_TAPS]);
                self.slew_countdown = 0;
                self.slew_steps = 60;
            }
        }
        if self.slew_steps > 0 && self.slew_countdown == 0 {
            let divisor = f32::from(self.slew_steps);
            for ear in 0..2 {
                for tap in 0..BANK_TAPS {
                    let difference = self.target[ear][tap] - self.current[ear][tap];
                    if self.slew_steps == 1 || difference.abs() < 1e-7 {
                        self.current[ear][tap] = self.target[ear][tap];
                    } else {
                        self.current[ear][tap] += difference / divisor;
                    }
                }
            }
            self.slew_steps -= 1;
            self.slew_countdown = 16;
        } else if self.slew_countdown > 0 {
            self.slew_countdown -= 1;
        }
        if !active && self.smoothing_remaining > 0 {
            self.smoothing_remaining -= 1;
        }

        let mut output = input;
        if self.tail_remaining > 0 || input != [0.0; 2] {
            for ear in 0..2 {
                self.ring[ear][self.cursor] = input[ear];
            }
            for ear in 0..2 {
                let mut sum = 0.0;
                for tap in 0..BANK_TAPS {
                    let mut index = self.cursor + BANK_TAPS - tap;
                    if index >= BANK_TAPS {
                        index -= BANK_TAPS;
                    }
                    sum += self.current[ear][tap] * self.ring[ear][index];
                }
                output[ear] = input[ear] + sum;
            }
            self.cursor = (self.cursor + 1) % BANK_TAPS;
            if input != [0.0; 2] {
                self.tail_remaining = BANK_TAPS as u16;
            } else {
                self.tail_remaining -= 1;
            }
        }
        output
    }
}

pub struct Filter {
    low: [f32; 2],
    previous: [f32; 2],
    gain: [f32; 2],
    spectral: Spectral,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            low: [0.0; 2],
            previous: [0.0; 2],
            gain: [1.0; 2],
            spectral: Spectral::default(),
        }
    }
}
impl Filter {
    pub fn is_bypassed(&self) -> bool {
        self.gain == [1.0; 2] && self.spectral.is_bypassed()
    }
    pub fn process(&mut self, input: [f32; 2], target: Target) -> [f32; 2] {
        // Fixed 48 kHz internal renderer. 700 Hz one-pole shelf, 20 ms smoothing.
        // It retains the established bass/proximity cue below the pinna region.
        let low = std::array::from_fn(|ear| {
            // Bilinear one-pole at 700 Hz: an explicit zero at Nyquist removes
            // the old exponential pole's high-band feedthrough. Coefficients
            // are fixed (k=tan(pi*700/48000)); no runtime trigonometry needed.
            const B: f32 = 0.043_837_175;
            const A: f32 = 1.0 - 2.0 * B;
            self.low[ear] = B * (input[ear] + self.previous[ear]) + A * self.low[ear];
            self.previous[ear] = input[ear];
            // Silent object tails must reach zero instead of entering the
            // subnormal range, where scalar floating point can become costly.
            if self.low[ear].abs() < 1e-20 {
                self.low[ear] = 0.0;
            }
            self.gain[ear] += (target.gain[ear] - self.gain[ear]) / 960.0;
            if (target.gain[ear] - self.gain[ear]).abs() < 1e-4 {
                self.gain[ear] = target.gain[ear];
            }
            input[ear] + (self.gain[ear] - 1.0) * self.low[ear]
        });
        self.spectral.process(low, target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn silent_tail_settles_without_subnormal_state() {
        let mut filter = Filter::default();
        let target = Target::from_gains([1.3, 0.6]);
        for _ in 0..1024 {
            filter.process([0.1, -0.1], target);
        }
        for _ in 0..4096 {
            filter.process([0.0; 2], target);
        }
        assert_eq!(filter.low, [0.0; 2]);
        assert_eq!(filter.process([0.0; 2], target), [0.0; 2]);
        assert!(filter.process([0.1; 2], target)[0] > 0.1);
    }
    fn render(
        enabled: bool,
        position: [f32; 3],
        distance_m: Option<f32>,
        bed: bool,
        room: bool,
        hardware: bool,
    ) -> Vec<f32> {
        let mut engine = crate::Engine::new(48000, 2);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf/hrtf-set.json");
        engine
            .replace_hrtf(
                crate::hrtf::NativeHrtfSet::load_calibrated(&path).unwrap(),
                0.0,
            )
            .unwrap();
        engine.near_field = Settings {
            enabled,
            ..Default::default()
        };
        engine.cinema.enabled = room;
        engine.cinema.monitor.hardware.enabled = hardware;
        engine.paused = false;
        engine.output_active = true;
        let mut source = crate::Source {
            kind: if bed {
                crate::SourceKind::Bed
            } else {
                crate::SourceKind::Object
            },
            bed_label: bed.then(|| "FrontLeft".into()),
            position,
            distance_m,
            gain: 1.0,
            target_gain: 1.0,
            availability: 1.0,
            availability_target: 1.0,
            ..Default::default()
        };
        let samples: Vec<_> = (0..24000)
            .map(|i| (i as f32 * std::f32::consts::TAU * 200.0 / 48000.0).sin() * 0.01)
            .collect();
        source.samples.write(0, 0, &samples);
        engine.sources.insert("obj:1".into(), source);
        engine.route_source_now("obj:1", 0).unwrap();
        // Keep the original direct path in both runs to isolate the correction.
        engine.set_direct_objects(true).unwrap();
        engine.direct_mix = 1.0;
        let mut out = vec![0.0; 48000];
        engine.render_into(&mut out, 2);
        assert!(out.iter().all(|x| x.is_finite()));
        out
    }
    #[test]
    fn near_field_changes_object_pcm_but_preserves_far_beds_and_blocked_modes() {
        // Direction-only coordinates must not auto-enable correction. Far
        // objects, beds, and hardware mode stay identical across the toggle.
        for (p, bed, room, hardware) in [
            ([1.0, 0.0, 0.0], false, false, false),
            ([1.0, 0.0, 0.0], true, false, false),
            ([0.25, 0.0, 0.0], true, false, false),
            ([0.25, 0.0, 0.0], false, false, true),
        ] {
            assert_eq!(
                render(false, p, None, bed, room, hardware),
                render(true, p, None, bed, room, hardware)
            );
        }
        // Explicit physical distance auto-enables correction. The direction
        // vector remains a bearing and has no role in this decision.
        let near_object = render(false, [0.25, 0.0, 0.0], Some(0.25), false, false, false);
        let far_object = render(false, [0.25, 0.0, 0.0], None, false, false, false);
        let near_energy: f32 = near_object[24000..].iter().map(|x| x * x).sum();
        let delta: f32 = near_object[24000..]
            .iter()
            .zip(&far_object[24000..])
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        assert!(
            delta / near_energy > 0.005,
            "near-field correction did not reach PCM"
        );
    }
    #[test]
    fn geometry_is_symmetric_bounded_and_far_is_identity() {
        let s = Settings {
            enabled: true,
            ..Default::default()
        };
        for radius in [0.0, 0.001, 0.2, 0.5, 0.99, 1.0, 4.0] {
            let a = gains([-radius, 0.0, 0.0], None, s);
            let b = gains([radius, 0.0, 0.0], None, s);
            assert_eq!(a, [b[1], b[0]]);
            // The proximity shelf raises both ears together, so the mean-square
            // unity bound only holds outside the near-field fade.
            assert!(a.iter().all(|x| x.is_finite() && *x > 0.0 && *x <= 3.5));
            if radius >= 1.0 {
                assert_eq!(a, [1.0; 2]);
            }
        }
        assert!(gains([-0.2, 0.0, 0.0], None, s)[0] > gains([-0.5, 0.0, 0.0], None, s)[0]);
        assert_eq!(gains([f32::NAN, 0.0, 0.0], None, s), [1.0; 2]);
        let turned = gains([-0.2, 0.0, 0.0], Some([0.0, 0.0, 1.0, 0.0]), s);
        assert_eq!(turned, gains([0.2, 0.0, 0.0], None, s));
    }
    #[test]
    fn frontal_and_rear_near_sources_keep_proximity_presence() {
        let s = Settings {
            enabled: true,
            ..Default::default()
        };
        let frontal = gains([0.0, 0.25, 0.0], None, s);
        let rear = gains([0.0, -0.25, 0.0], None, s);
        assert!(frontal.iter().all(|gain| *gain > 1.0));
        assert!(rear.iter().all(|gain| *gain > 1.0));
        assert_eq!(frontal, rear);
        assert_eq!(gains([0.0, 1.0, 0.0], None, s), [1.0; 2]);
        assert_eq!(gains([0.0, -1.0, 0.0], None, s), [1.0; 2]);
    }

    #[test]
    fn near_field_adds_radial_cues_but_cannot_replace_front_back_hrtf() {
        let settings = Settings {
            enabled: true,
            ..Default::default()
        };
        let close = gains([0.0, 0.3, 0.0], None, settings);
        let farther = gains([0.0, 0.8, 0.0], None, settings);
        assert!(close[0] > farther[0]);
        assert_eq!(close, gains([0.0, -0.3, 0.0], None, settings));
        assert_eq!(farther, gains([0.0, -0.8, 0.0], None, settings));
    }
    #[test]
    fn static_distance_and_dry_wet_cues_remain_monotonic_to_the_floor() {
        let settings = Settings {
            enabled: true,
            ..Default::default()
        };
        let mut previous_front = [1.0_f32; 2];
        let mut previous_ild_db = 0.0_f32;
        let mut previous_reflection = 1.0_f32;
        for radius in [1.0, 0.9, 0.8, 0.7, 0.6, 0.5, 0.4, 0.3, 0.2] {
            let front = gains([0.0, radius, 0.0], None, settings);
            assert!(front[0] >= previous_front[0]);
            assert!(front[1] >= previous_front[1]);
            assert_eq!(front, gains([0.0, -radius, 0.0], None, settings));
            previous_front = front;

            let lateral = gains([-radius, 0.0, 0.0], None, settings);
            let ild_db = 20.0 * (lateral[0] / lateral[1]).log10();
            assert!(
                ild_db >= previous_ild_db - 1e-6,
                "lateral ILD did not grow as the source approached at {radius} m"
            );
            previous_ild_db = ild_db;

            let reflection = reflection_gain([0.0, radius, 0.0], Some(radius), false, settings);
            assert!(reflection <= previous_reflection);
            previous_reflection = reflection;
        }
        // The 0.2 m floor applies consistently to direct presence, lateral
        // shading and the room send instead of only to the direct gains.
        assert_eq!(gains([0.0, 0.1, 0.0], None, settings), gains([0.0, 0.2, 0.0], None, settings));
        assert_eq!(gains([-0.1, 0.0, 0.0], None, settings), gains([-0.2, 0.0, 0.0], None, settings));
        assert_eq!(reflection_gain([0.0, 0.1, 0.0], Some(0.1), false, settings), 0.4);
        assert_eq!(reflection_gain([0.0, 0.2, 0.0], Some(0.2), false, settings), 0.4);
    }
    #[test]
    fn bypass_is_exact_and_toggle_is_smooth() {
        let mut f = Filter::default();
        let unity = Target::from_gains([1.0; 2]);
        let modified = Target::from_gains([1.3, 0.55]);
        for i in 0..4800 {
            let x = (i as f32 * 0.17).sin();
            assert_eq!(f.process([x, x], unity), [x, x]);
        }
        let mut previous = f.process([0.1; 2], unity);
        for i in 0..24000 {
            let output = f.process([0.1; 2], if i < 4800 { modified } else { unity });
            assert!(output.iter().all(|x| x.is_finite()));
            if i > 100 {
                assert!((output[0] - previous[0]).abs() < 0.001);
            }
            previous = output;
        }
        assert_eq!(previous, [0.1; 2]);
    }

    #[test]
    fn physical_metres_and_room_ratio_are_independent_of_manual_scale() {
        for scale in [0.25, 0.5, 1.0, 2.0, 4.0] {
            let settings = Settings {
                enabled: true,
                metres_per_unit: scale,
            };
            assert_eq!(
                distance([2.0, 0.0, 0.0], Some(0.3), false, settings),
                Some(0.3)
            );
            assert!(
                (reflection_gain([2.0, 0.0, 0.0], Some(0.3), false, settings) - 0.475).abs() < 1e-6
            );
            assert_eq!(
                distance([0.5, 0.0, 0.0], None, false, settings),
                Some(0.5 * scale)
            );
            assert_eq!(reflection_gain([0.0; 3], None, false, settings), 1.0);
            assert_eq!(distance([0.1, 0.0, 0.0], None, true, settings), None);
            assert_eq!(distance([0.1, 0.0, 0.0], Some(0.3), true, settings), None);
            assert_eq!(reflection_gain([0.1, 0.0, 0.0], None, true, settings), 1.0);
        }
        let off = Settings::default();
        assert_eq!(distance([0.1, 0.0, 0.0], None, false, off), None);
        for invalid in [f32::NAN, f32::INFINITY, -0.1, 0.0] {
            assert_eq!(distance([0.1, 0.0, 0.0], Some(invalid), false, off), None);
            assert_eq!(
                reflection_gain([0.1, 0.0, 0.0], Some(invalid), false, off),
                1.0
            );
        }
    }

    #[test]
    fn near_field_shelf_does_not_leak_a_constant_high_frequency_gain() {
        let target = Target::from_gains([1.3, 0.6]);
        for hz in [125.0, 700.0, 4000.0, 8000.0, 16000.0] {
            let mut f = Filter::default();
            let mut input_energy = 0.0_f64;
            let mut output_energy = [0.0_f64; 2];
            for i in 0..48000 {
                let x = 0.1 * (std::f32::consts::TAU * hz * i as f32 / 48000.0).sin();
                let y = f.process([x; 2], target);
                if i >= 24000 {
                    input_energy += f64::from(x).powi(2);
                    for ear in 0..2 {
                        output_energy[ear] += f64::from(y[ear]).powi(2);
                    }
                }
            }
            if hz >= 8000.0 {
                for power in output_energy {
                    assert!(
                        (10.0 * (power / input_energy).log10()).abs() < 0.05,
                        "pinna band coloured at {hz}Hz"
                    );
                }
            }
        }
    }

    #[test]
    fn measured_full_band_bank_is_valid_directional_and_distance_sensitive() {
        assert_eq!(&BANK[..8], BANK_MAGIC);
        assert_eq!(BANK.len(), BANK_EXPECTED_BYTES);
        assert_eq!(read_u32(BANK, 8) as usize, BANK_DIRECTIONS);
        assert_eq!(read_u32(BANK, 12) as usize, BANK_TAPS);
        assert_eq!(read_u32(BANK, 16) as usize, BANK_DISTANCES);
        assert_eq!(read_f32(BANK, 20), 0.5);
        assert_eq!(read_f32(BANK, 24), 0.75);

        let mut front_close = [[0.0; BANK_TAPS]; 2];
        let mut front_farther = [[0.0; BANK_TAPS]; 2];
        let mut left_close = [[0.0; BANK_TAPS]; 2];
        assert!(bank::coefficients([0.0, 1.0, 0.0], 0.5, &mut front_close));
        assert!(bank::coefficients([0.0, 1.0, 0.0], 0.9, &mut front_farther));
        assert!(bank::coefficients([-1.0, 0.0, 0.0], 0.5, &mut left_close));
        assert_ne!(front_close, left_close);
        let close_energy: f32 = front_close
            .iter()
            .flatten()
            .map(|tap| tap * tap)
            .sum();
        let farther_energy: f32 = front_farther
            .iter()
            .flatten()
            .map(|tap| tap * tap)
            .sum();
        assert!(close_energy > farther_energy);

        // A 4 kHz projection proves the measured residual reaches the pinna
        // band rather than being another sub-1 kHz shelf.
        let mut real = 0.0_f64;
        let mut imaginary = 0.0_f64;
        for (tap, coefficient) in front_close[0].iter().enumerate() {
            let phase =
                std::f64::consts::TAU * 4_000.0 * tap as f64 / f64::from(48_000_u32);
            real += f64::from(*coefficient) * phase.cos();
            imaginary -= f64::from(*coefficient) * phase.sin();
        }
        assert!(real.hypot(imaginary) > 0.02);

        assert!(bank::coefficients([0.0, 1.0, 0.0], 1.0, &mut front_close) == false);
        assert_eq!(front_close, [[0.0; BANK_TAPS]; 2]);
    }

    #[test]
    fn spatial_targets_reach_the_full_band_filter_and_bypass_again() {
        let settings = Settings {
            enabled: true,
            ..Default::default()
        };
        let close = target([0.0, 0.5, 0.0], None, settings);
        assert!(close.direction.is_some());
        assert_eq!(close.gain, gains([0.0, 0.5, 0.0], None, settings));
        assert_eq!(target([0.0, 1.0, 0.0], None, settings), Target::identity());

        let mut full = Filter::default();
        let mut legacy = Filter::default();
        let mut difference = 0.0_f32;
        for i in 0..4800 {
            let x = if i % 97 == 0 { 0.2 } else { -0.02 };
            let a = full.process([x, -x], close);
            let b = legacy.process([x, -x], Target::from_gains(close.gain));
            difference += (a[0] - b[0]).abs() + (a[1] - b[1]).abs();
        }
        assert!(difference > 0.01, "measured bank did not reach PCM");

        let unity = Target::identity();
        for _ in 0..12_000 {
            let _ = full.process([0.0; 2], unity);
        }
        assert!(full.is_bypassed());
        assert_eq!(full.process([0.25, -0.25], unity), [0.25, -0.25]);
    }
}
