//! MPEG-H playback dynamics, evaluated on the current render quantum only.
//! No file access, programme scan, preroll, additional queue or retained PCM.
//! The existing quantum is rendered before its gain is chosen, including the
//! first audible quantum. User volume and Apple makeup remain downstream.
#[derive(Clone, Copy, Default)]
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}
impl Filter {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        if y.abs() < 1e-30 && self.z.iter().all(|v| v.abs() < 1e-30) {
            self.z = [0.; 2];
        }
        y
    }
}

pub(super) struct RealtimeBalance {
    rate: f64,
    filters: [[Filter; 2]; 2],
    envelope: f64,
    gain: f64,
    primed: bool,
    silent_frames: usize,
}
impl RealtimeBalance {
    pub fn new(rate: u32) -> Self {
        let rate = f64::from(rate.max(8000));
        let k = (std::f64::consts::PI * 1681.974450955533 / rate).tan();
        let vh = 10f64.powf(3.999843853973347 / 20.);
        let vb = vh.powf(0.4996667741545416);
        let q = 0.7071752369554196;
        let a = 1. + k / q + k * k;
        let shelf = Filter {
            b: [(vh + vb * k / q + k * k) / a, 2. * (k * k - vh) / a,
                (vh - vb * k / q + k * k) / a],
            a: [2. * (k * k - 1.) / a, (1. - k / q + k * k) / a],
            ..Default::default()
        };
        let k = (std::f64::consts::PI * 38.13547087602444 / rate).tan();
        let q = 0.5003270373238773;
        let a = 1. + k / q + k * k;
        let high = Filter {
            b: [1., -2., 1.],
            a: [2. * (k * k - 1.) / a, (1. - k / q + k * k) / a],
            ..Default::default()
        };
        Self { rate, filters: [[shelf, high]; 2], envelope: 0., gain: 1.,
            primed: false, silent_frames: 0 }
    }

    pub fn reset(&mut self) {
        for ear in &mut self.filters {
            for filter in ear { filter.z = [0.; 2]; }
        }
        self.envelope = 0.;
        self.gain = 1.;
        self.primed = false;
        self.silent_frames = 0;
    }

    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        if frames.is_empty() { return; }
        let mut power = 0.;
        let mut raw_power = 0.;
        for frame in frames.iter_mut() {
            for (ear, x) in frame.iter_mut().enumerate() {
                if !x.is_finite() { *x = 0.; }
                let x = f64::from(*x);
                raw_power += x * x;
                let y = self.filters[ear][0].run(x);
                let y = self.filters[ear][1].run(y);
                power += y * y;
            }
        }
        power /= frames.len() as f64;
        let level = -0.691 + 10. * power.max(1e-30).log10();
        // Do not raise silence, noise or filter tails. Re-prime at a new onset
        // after a gap, instead of borrowing the preceding quiet section's gain.
        if level < -60. || raw_power / (frames.len() as f64) < 1e-10 {
            self.silent_frames += frames.len();
            if self.silent_frames as f64 >= self.rate * 0.1 {
                self.primed = false;
                self.envelope = 0.;
            }
            for frame in frames { for x in frame { *x *= self.gain as f32; } }
            return;
        }
        self.silent_frames = 0;
        // Immediate response to the current block; the short release avoids
        // chasing waveform troughs. No integrated/whole-song history exists.
        let decay = (-(frames.len() as f64) / (self.rate * 0.18)).exp();
        self.envelope = power.max(self.envelope * decay);
        let level = -0.691 + 10. * self.envelope.max(1e-30).log10();
        // Existing +1.8 dB format calibration and optional +1.5 dB Apple
        // alignment are applied once, after this short-envelope target.
        // The envelope/recovery margin keeps the complete output below its
        // instantaneous target; full rendered tracks are checked separately.
        let target = 10f64.powf((-17.0 - level).clamp(-30., 6.) / 20.);
        if !self.primed {
            self.gain = target;
            self.primed = true;
        }
        // A 1 ms attack handles a later sudden onset; the first audible block
        // already starts at its own gain. Recovery is deliberately slower.
        let attack_frames = (self.rate * 0.001).round().max(1.) as usize;
        let down_step = (target - self.gain).min(0.) / attack_frames as f64;
        let release = 1. - (-1. / (self.rate * 0.35)).exp();
        for frame in frames {
            if self.gain > target { self.gain = (self.gain + down_step).max(target); }
            else { self.gain += (target - self.gain) * release; }
            for x in frame { *x *= self.gain as f32; }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(rate: u32, offset: usize, amplitude: f32) -> Vec<[f32; 2]> {
        (offset..offset + 1024).map(|i| {
            let x = amplitude * (i as f64 * 2000. * std::f64::consts::PI / f64::from(rate)).sin() as f32;
            [x, -0.7 * x]
        }).collect()
    }
    fn rms(frames: &[[f32; 2]]) -> f64 {
        (frames.iter().map(|f| f64::from(f[0]).powi(2)).sum::<f64>() / frames.len() as f64).sqrt()
    }
    #[test]
    fn first_audible_block_is_balanced_without_a_six_second_gain_step() {
        for rate in [44100, 48000, 96000] {
            for amplitude in [0.04, 0.8] {
                let mut d = RealtimeBalance::new(rate);
                let mut first = tone(rate, 0, amplitude); d.process(&mut first);
                let first_rms = rms(&first);
                let mut worst = 0f64;
                for block in 1..(rate as usize * 8 / 1024) {
                    let mut pcm = tone(rate, block * 1024, amplitude); d.process(&mut pcm);
                    worst = worst.max((20. * (rms(&pcm) / first_rms).log10()).abs());
                    for f in pcm { assert!((f[1] + 0.7 * f[0]).abs() < 1e-6); }
                }
                assert!(worst < 0.4, "{rate} {amplitude}: late gain drift {worst}");
            }
        }
    }
    #[test]
    fn quiet_and_loud_sources_converge_and_silence_does_not_prime_gain() {
        let mut output = Vec::new();
        for amplitude in [0.1, 0.8] {
            let mut d = RealtimeBalance::new(48000);
            for _ in 0..100 { let mut silence = [[0.; 2]; 1024]; d.process(&mut silence); assert_eq!(silence, [[0.; 2]; 1024]); }
            let mut pcm = tone(48000, 0, amplitude); d.process(&mut pcm); output.push(rms(&pcm));
        }
        assert!((20. * (output[0] / output[1]).log10()).abs() < 0.2);
    }
    #[test]
    fn reset_releases_source_state_and_invalid_samples_remain_finite() {
        let mut d = RealtimeBalance::new(48000);
        let mut loud = tone(48000, 0, 1.); d.process(&mut loud); d.reset();
        let mut fresh = RealtimeBalance::new(48000);
        let mut a = tone(48000, 0, 0.05); let mut b = a.clone();
        d.process(&mut a); fresh.process(&mut b); assert_eq!(a, b);
        let mut invalid = [[f32::NAN, f32::INFINITY]; 1024]; d.process(&mut invalid);
        assert!(invalid.iter().flatten().all(|v| v.is_finite()));
    }
    #[test]
    fn new_onset_after_silence_does_not_reuse_quiet_gain() {
        let mut d = RealtimeBalance::new(48000);
        let mut quiet = tone(48000, 0, 0.002); d.process(&mut quiet);
        for _ in 0..20 { let mut silence = [[0.; 2]; 1024]; d.process(&mut silence); }
        let mut loud = tone(48000, 0, 0.8); d.process(&mut loud);
        let mut fresh = RealtimeBalance::new(48000);
        let mut expected = tone(48000, 0, 0.8); fresh.process(&mut expected);
        assert!((20. * (rms(&loud) / rms(&expected)).log10()).abs() < 0.01);
    }
}
