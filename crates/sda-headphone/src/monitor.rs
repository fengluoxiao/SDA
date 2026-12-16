//! Transparent digital monitor controls, independent of room correction.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Settings {
    pub hardware: HardwareSettings,
    pub enabled: bool,
    pub level_db: f32,
    pub dim: bool,
    pub dim_db: f32,
    pub muted: bool,
    pub bass_enabled: bool,
    pub crossover_hz: f32,
    pub bass_db: f32,
    pub outputs: BTreeMap<String, Output>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            hardware: Default::default(),
            enabled: false,
            level_db: 0.0,
            dim: false,
            dim_db: -20.0,
            muted: false,
            bass_enabled: false,
            crossover_hz: 80.0,
            bass_db: 0.0,
            outputs: BTreeMap::new(),
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Output {
    pub trim_db: f32,
    pub delay_ms: f32,
    pub invert: bool,
    pub muted: bool,
}
impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        self.hardware.validate()?;
        let bounded = |v: f32, lo, hi| v.is_finite() && v >= lo && v <= hi;
        if !bounded(self.level_db, -80.0, 0.0)
            || !bounded(self.dim_db, -40.0, 0.0)
            || !bounded(self.crossover_hz, 40.0, 160.0)
            || !bounded(self.bass_db, -24.0, 6.0)
            || self.outputs.len() > 32
        {
            return Err("invalid monitor settings".into());
        }
        for (name, output) in &self.outputs {
            if !OUTPUT_NAMES.contains(&name.as_str())
                || !bounded(output.trim_db, -24.0, 6.0)
                || !bounded(output.delay_ms, 0.0, 20.0)
            {
                return Err("invalid monitor output".into());
            }
        }
        Ok(())
    }
    pub fn gain(&self, name: &str) -> f32 {
        if !self.enabled {
            return 1.0;
        }
        self.outputs.get(name).map_or(1.0, |o| {
            if o.muted {
                0.0
            } else {
                db(o.trim_db) * if o.invert { -1.0 } else { 1.0 }
            }
        })
    }
    pub fn master_gain(&self) -> f32 {
        if !self.enabled {
            1.0
        } else if self.muted {
            0.0
        } else {
            db(self.level_db + if self.dim { self.dim_db } else { 0.0 })
        }
    }
    pub fn delay(&self, name: &str) -> usize {
        if !self.enabled {
            0
        } else {
            self.outputs
                .get(name)
                .map_or(0, |o| (o.delay_ms * 48.0).round() as usize)
        }
    }
    pub fn max_delay(&self) -> usize {
        self.outputs
            .keys()
            .map(|n| self.delay(n))
            .max()
            .unwrap_or(0)
    }
    /// Room output alignment is part of the selected virtual room. It retains
    /// speaker trim and arrival alignment, but intentionally excludes monitor
    /// controls such as mute and phase inversion.
    pub fn alignment_filter(&self, name: &str, pair: (Vec<f32>, Vec<f32>)) -> (Vec<f32>, Vec<f32>) {
        let output = self.outputs.get(name);
        let delay = output.map_or(0, |o| (o.delay_ms * 48.0).round() as usize);
        let gain = output.map_or(1.0, |o| db(o.trim_db));
        let process = |v: Vec<f32>| {
            std::iter::repeat_n(0.0, delay)
                .chain(v.into_iter().map(|x| x * gain))
                .collect()
        };
        (process(pair.0), process(pair.1))
    }
    pub fn max_alignment_delay(&self) -> usize {
        self.outputs
            .values()
            .map(|o| (o.delay_ms * 48.0).round() as usize)
            .max()
            .unwrap_or(0)
    }
    pub fn filter(&self, name: &str, pair: (Vec<f32>, Vec<f32>)) -> (Vec<f32>, Vec<f32>) {
        let delay = self.delay(name);
        let gain = self.gain(name);
        let process = |v: Vec<f32>| {
            std::iter::repeat_n(0.0, delay)
                .chain(v.into_iter().map(|x| x * gain))
                .collect()
        };
        (process(pair.0), process(pair.1))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct HardwareSettings {
    pub enabled: bool,
    pub input_db: f32,
    pub dac_bits: u32,
    pub line_rms: f32,
    pub gain_db: f32,
    pub rail_v: f32,
    pub current_a: f32,
    pub load_ohms: f32,
    pub output_ohms: f32,
    pub bandwidth_hz: f32,
}
impl Default for HardwareSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            input_db: 0.0,
            dac_bits: 24,
            line_rms: 2.0,
            gain_db: 26.0,
            rail_v: 28.0,
            current_a: 7.0,
            load_ohms: 8.0,
            output_ohms: 0.05,
            bandwidth_hz: 60000.0,
        }
    }
}
impl HardwareSettings {
    pub fn validate(&self) -> Result<(), String> {
        for (v, lo, hi) in [
            (self.input_db, -60.0, 12.0),
            (self.line_rms, 0.1, 12.0),
            (self.gain_db, 0.0, 40.0),
            (self.rail_v, 1.0, 80.0),
            (self.current_a, 0.01, 30.0),
            (self.load_ohms, 2.0, 600.0),
            (self.output_ohms, 0.0, 20.0),
            (self.bandwidth_hz, 5000.0, 250000.0),
        ] {
            if !v.is_finite() || v < lo || v > hi {
                return Err("invalid hardware parameter".into());
            }
        }
        if !(8..=24).contains(&self.dac_bits) {
            return Err("invalid DAC precision".into());
        }
        Ok(())
    }
}

fn db(v: f32) -> f32 {
    10_f32.powf(v / 20.0)
}
pub const OUTPUT_NAMES: &[&str] = &[
    "Center",
    "FrontHeightLeft",
    "FrontHeightRight",
    "FrontLeft",
    "FrontRight",
    "I_L_000",
    "I_L_L045",
    "I_L_R045",
    "I_M_000",
    "I_M_180",
    "I_M_L030",
    "I_M_L060",
    "I_M_L090",
    "I_M_L135",
    "I_M_R030",
    "I_M_R060",
    "I_M_R090",
    "I_M_R135",
    "I_T_000",
    "I_U_000",
    "I_U_180",
    "I_U_L045",
    "I_U_L090",
    "I_U_L135",
    "I_U_R045",
    "I_U_R090",
    "I_U_R135",
    "LFE",
    "LFE2",
    "LowerCenter",
    "LowerFrontLeft",
    "LowerFrontRight",
    "RearHeightLeft",
    "RearHeightRight",
    "RearLeft",
    "RearRight",
    "Surround1Left",
    "Surround1Right",
    "SurroundLeft",
    "SurroundRight",
    "TopFrontLeft",
    "TopFrontRight",
    "TopMiddleLeft",
    "TopMiddleRight",
    "TopRearLeft",
    "TopRearRight",
    "UpperCenter",
    "UpperFrontLeft",
    "UpperFrontRight",
    "UpperRearLeft",
    "UpperRearRight",
    "WideLeft",
    "WideRight",
];
