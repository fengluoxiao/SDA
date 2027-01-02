//! Native-side reader for SDA packed binaural assets.
//!
//! It shares the web manifest format so the future partitioned-convolution
//! engine selects exactly the same 61-direction calibrated dense measurements.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{OpenOptions, read},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default)]
    triangle_support_file: Option<String>,
    sample_rate: u32,
    calibration_version: Option<u32>,
    complete_subject: Option<bool>,
    subject_id: Option<String>,
    personal_sofa_version: Option<u32>,
    parametric_hrtf_version: Option<u32>,
    measured_response_version: Option<u32>,
    shared_depth_version: Option<u32>,
    #[serde(default)]
    shared_reference_version: Option<u32>,
    #[serde(default)]
    shared_clarity_version: Option<u32>,
    #[serde(default)]
    source: Option<ManifestSource>,
    processing: Processing,
    positions: Vec<Position>,
}

#[derive(Debug, Deserialize)]
struct ManifestSource {
    name: Option<String>,
}

fn default_spatial_cue_gain() -> f32 {
    1.0
}

/// Optional asset policy; omitted retains the existing motion attenuation.
/// This controls bundled residual excitation only, never source/direct gain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum SpatialCueMotion {
    #[default]
    Attenuated,
    Continuous,
}

#[derive(Debug, Deserialize)]
struct Processing {
    calibrated: bool,
    #[serde(default, rename = "historicalInterpolation")]
    historical_interpolation: bool,
    #[serde(default, rename = "historicalInterpolationMode")]
    historical_interpolation_mode: Option<String>,
    #[serde(default, rename = "mobileDirectOnly")]
    mobile_direct_only: bool,
    #[serde(default, rename = "spatialCues")]
    spatial_cues: bool,
    #[serde(default = "default_spatial_cue_gain", rename = "spatialCueGain")]
    spatial_cue_gain: f32,
    #[serde(default, rename = "spatialCueWindow")]
    spatial_cue_window: crate::spatial_cues::CueWindow,
    #[serde(default, rename = "spatialCueMotion")]
    spatial_cue_motion: SpatialCueMotion,
    #[serde(default, rename = "frontEarIsolation")]
    front_ear_isolation: bool,
    #[serde(default, rename = "preserveMeasurements")]
    preserve_measurements: bool,
    #[serde(default, rename = "preserveSamples")]
    preserve_samples: bool,
    #[serde(default, rename = "diffuseField")]
    diffuse_field: Option<DiffuseFieldProcessing>,
    #[serde(default, rename = "diffuseFieldFilter")]
    diffuse_field_filter: Option<PrecomputedDiffuseFieldFilter>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum DiffuseFieldState {
    PublisherEqualized,
    Unverified,
    NotEqualized,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum DiffuseFieldPreparation {
    None,
    SdaHdfDtfV1,
    SdaHdfDtfV2,
}

impl DiffuseFieldPreparation {
    fn method(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::SdaHdfDtfV1 => Some(crate::diffuse_field::LEGACY_ALGORITHM),
            Self::SdaHdfDtfV2 => Some(crate::diffuse_field::ALGORITHM),
        }
    }

    fn is_sda(self) -> bool {
        self.method().is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DiffuseFieldSelection {
    Off,
    Global,
    PerSource,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiffuseFieldProcessing {
    state: DiffuseFieldState,
    preparation: DiffuseFieldPreparation,
    method: Option<String>,
    per_ear: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrecomputedDiffuseFieldFilter {
    schema_version: u32,
    method: String,
    sample_rate: u32,
    taps: usize,
    source_sha256: String,
    filter_sha256: String,
    left: Vec<f32>,
    right: Vec<f32>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct Position {
    pub azimuth: f64,
    pub elevation: f64,
    dry: String,
    wet: String,
}

#[derive(Debug, Clone)]
pub struct NativeHrtfSet {
    preparation_id: u64,
    covariance_extent: bool,
    historical_interpolation: bool,
    mobile_direct_only: bool,
    spatial_cues: bool,
    spatial_cue_gain: f32,
    spatial_cue_window: crate::spatial_cues::CueWindow,
    spatial_cue_motion: SpatialCueMotion,
    spatial_cues_active: bool,
    shared_depth_enabled: bool,
    shared_reference_enabled: bool,
    speaker_tap_floor: usize,
    shared_clarity_enabled: bool,
    shared_depth: Option<std::sync::Arc<crate::shared_depth::Bank>>,
    // Immutable response-energy coefficients, bounded by layout and 2D/3D
    // policy for the selected raw/equalized cache. Shared by preparation
    // snapshots; never stores programme audio.
    diffuse_references: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<(usize, &'static str, bool), std::sync::Arc<Vec<f64>>>,
        >,
    >,
    raw_cache: std::sync::Arc<Vec<StereoIr>>,
    raw_directional_grid: crate::directional::Grid,
    diffuse_field_cache: Option<std::sync::Arc<Vec<StereoIr>>>,
    diffuse_field_grid: Option<crate::directional::Grid>,
    diffuse_field_filter: Option<std::sync::Arc<crate::diffuse_field::Filter>>,
    local_diffuse_field_cache: Option<std::sync::Arc<Vec<StereoIr>>>,
    local_diffuse_field_grid: Option<crate::directional::Grid>,
    local_diffuse_field_model:
        Option<std::sync::Arc<crate::diffuse_field::LocalDiffuseField>>,
    diffuse_field_source_sha256: Option<String>,
    diffuse_field_enabled: bool,
    per_source_diffuse_field_enabled: bool,
    diffuse_field_provenance: crate::diffuse_field::Provenance,
    front_ear_isolation: bool,
    pub cinema: crate::cinema::Settings,
    pub room_profile: Option<std::sync::Arc<crate::cinema::RoomProfile>>,
    speaker_prepared: std::collections::HashMap<
        (String, String, u32),
        std::sync::Arc<crate::convolution::PreparedStereoFilter>,
    >,
    pub sample_rate: u32,
    pub subject_id: Option<String>,
    pub complete_subject: bool,
    positions: std::sync::Arc<Vec<Position>>,
    cache: std::sync::Arc<Vec<StereoIr>>,
    directional_grid: crate::directional::Grid,
    speaker_set: Option<Box<NativeHrtfSet>>,
    prepared: std::collections::HashMap<(i32, i32, u32), crate::convolution::PreparedStereoFilter>,
}

#[derive(Debug, Clone)]
pub struct StereoIr {
    pub azimuth: f64,
    pub elevation: f64,
    /// Packed contiguous `[left][right]` f32 samples, matching web assets.
    pub dry: Vec<f32>,
    pub wet: Vec<f32>,
}

fn manifest_diffuse_field_provenance(
    manifest: &Manifest,
) -> Result<crate::diffuse_field::Provenance, String> {
    const SADIE_DFE_METHOD: &str = "sadie-ii-two-stage-dfe";

    if let Some(field) = &manifest.processing.diffuse_field {
        if !field.per_ear {
            return Err("diffuseField provenance must declare per-ear processing".into());
        }
        return match (field.state, field.preparation) {
            (DiffuseFieldState::PublisherEqualized, DiffuseFieldPreparation::None) => {
                if field.method.as_deref() != Some(SADIE_DFE_METHOD) {
                    return Err(
                        "publisher-equalized diffuse field requires the SADIE II method".into(),
                    );
                }
                Ok(crate::diffuse_field::Provenance::PublisherEqualized)
            }
            (DiffuseFieldState::PublisherEqualized, preparation) if preparation.is_sda() => {
                Err("publisher-equalized diffuse field cannot also request SDA preparation".into())
            }
            (state, preparation) if preparation.is_sda() => {
                if field.method.as_deref() != preparation.method() {
                    return Err(
                        "SDA diffuse-field preparation method does not match its version".into(),
                    );
                }
                Ok(if state == DiffuseFieldState::Unverified {
                    crate::diffuse_field::Provenance::Unverified
                } else {
                    crate::diffuse_field::Provenance::NotEqualized
                })
            }
            (
                DiffuseFieldState::Unverified | DiffuseFieldState::NotEqualized,
                DiffuseFieldPreparation::None,
            ) => {
                if field.method.is_some() {
                    return Err(
                        "unprepared diffuse field must not declare a preparation method".into(),
                    );
                }
                Ok(if field.state == DiffuseFieldState::Unverified {
                    crate::diffuse_field::Provenance::Unverified
                } else {
                    crate::diffuse_field::Provenance::NotEqualized
                })
            }
            _ => Err("unsupported diffuse-field provenance and preparation combination".into()),
        };
    }
    // Older SADIE II manifests predate the explicit field. Their published
    // source name is sufficient to avoid applying a second diffuse-field
    // equalizer. Unknown imports retain the unverified default.
    let sadie = manifest
        .source
        .as_ref()
        .and_then(|source| source.name.as_deref())
        .is_some_and(|name| name.contains("SADIE II"));
    Ok(if sadie {
        crate::diffuse_field::Provenance::PublisherEqualized
    } else {
        crate::diffuse_field::Provenance::Unverified
    })
}

fn sha256_hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn normalized_recipe_sha256(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
            continue;
        }
        hasher.update([*byte]);
    }
    hasher.finalize().into()
}

/// Stable digest of the exact source HRTF samples and geometry on which a
/// precomputed diffuse-field FIR was designed. Shared clarity is identified by
/// its versioned transform and recipe digest instead of hashing platform-
/// dependent post-transform floats. This hashes transfer-function coefficients
/// only, never programme audio.
fn prepared_hrtf_source_sha256(
    cache: &[StereoIr],
    sample_rate: u32,
    shared_clarity: bool,
) -> String {
    let mut hasher = Sha256::new();
    if shared_clarity {
        hasher.update(b"sda-hrtf-dfe-source-v2\0");
        hasher.update(crate::shared_clarity::PROFILE_MARKER.as_bytes());
        hasher.update(b"\0");
        hasher.update(normalized_recipe_sha256(include_bytes!(
            "../assets/shared-clarity/recipe.json"
        )));
        hasher.update(sample_rate.to_le_bytes());
    } else {
        hasher.update(b"sda-hrtf-dfe-source-v1\0");
    }
    hasher.update((cache.len() as u64).to_le_bytes());
    for ir in cache {
        hasher.update(ir.azimuth.to_bits().to_le_bytes());
        hasher.update(ir.elevation.to_bits().to_le_bytes());
        hasher.update((ir.dry.len() as u64).to_le_bytes());
        for sample in &ir.dry {
            hasher.update(sample.to_le_bytes());
        }
        hasher.update((ir.wet.len() as u64).to_le_bytes());
        for sample in &ir.wet {
            hasher.update(sample.to_le_bytes());
        }
    }
    sha256_hex(hasher)
}

fn diffuse_field_filter_sha256(filter: &crate::diffuse_field::Filter, method: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b"\0");
    let (left, right) = filter.taps_pair();
    for sample in left.iter().chain(right) {
        hasher.update(sample.to_le_bytes());
    }
    sha256_hex(hasher)
}

fn precomputed_diffuse_field_filter(
    manifest: &Manifest,
    provenance: crate::diffuse_field::Provenance,
    source_sha256: &str,
) -> Result<Option<std::sync::Arc<crate::diffuse_field::Filter>>, String> {
    let preparation = manifest
        .processing
        .diffuse_field
        .as_ref()
        .map(|field| field.preparation);
    let preparation_declared = preparation.is_some_and(DiffuseFieldPreparation::is_sda);
    let Some(precomputed) = &manifest.processing.diffuse_field_filter else {
        if !provenance.may_apply_residual() {
            return Ok(None);
        }
        if preparation_declared {
            return Err("diffuseField declares SDA preparation but diffuseFieldFilter is missing".into());
        }
        return Err(
            "HRTF asset has no precomputed diffuseFieldFilter; regenerate or re-import it".into(),
        );
    };
    if !provenance.may_apply_residual() {
        return Err("publisher-equalized HRTF must not carry a residual diffuseFieldFilter".into());
    }
    let Some(expected_method) = preparation.and_then(DiffuseFieldPreparation::method) else {
        return Err("diffuseFieldFilter requires a versioned SDA diffuseField preparation".into());
    };
    if precomputed.schema_version != 1 {
        return Err(format!(
            "unsupported diffuseFieldFilter schemaVersion {}",
            precomputed.schema_version
        ));
    }
    if precomputed.method != expected_method {
        return Err(format!(
            "diffuseFieldFilter method {} does not match preparation {}",
            precomputed.method, expected_method
        ));
    }
    if precomputed.sample_rate != manifest.sample_rate {
        return Err("diffuseFieldFilter sampleRate does not match its HRTF asset".into());
    }
    if precomputed.taps != crate::diffuse_field::FILTER_TAPS
        || precomputed.left.len() != precomputed.taps
        || precomputed.right.len() != precomputed.taps
    {
        return Err(format!(
            "diffuseFieldFilter must contain {} taps per ear",
            crate::diffuse_field::FILTER_TAPS
        ));
    }
    if precomputed.source_sha256 != source_sha256 {
        return Err("diffuseFieldFilter sourceSha256 does not match the HRTF samples".into());
    }
    let filter = crate::diffuse_field::Filter::from_taps(
        precomputed.left.clone(),
        precomputed.right.clone(),
    )?;
    if precomputed.filter_sha256 != diffuse_field_filter_sha256(&filter, &precomputed.method) {
        return Err("diffuseFieldFilter filterSha256 does not match its coefficients".into());
    }
    Ok(Some(std::sync::Arc::new(filter)))
}

impl NativeHrtfSet {
    fn next_preparation_id() -> u64 {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
    pub(crate) fn preparation_id(&self) -> u64 {
        self.preparation_id
    }
    pub(crate) fn diffuse_field_enabled(&self) -> bool {
        self.diffuse_field_enabled
    }
    pub(crate) fn per_source_diffuse_field_enabled(&self) -> bool {
        self.per_source_diffuse_field_enabled
    }
    pub(crate) fn diffuse_field_provenance(&self) -> crate::diffuse_field::Provenance {
        self.diffuse_field_provenance
    }
    pub(crate) fn diffuse_field_filter(
        &self,
    ) -> Option<&std::sync::Arc<crate::diffuse_field::Filter>> {
        self.diffuse_field_filter.as_ref()
    }
    #[cfg(test)]
    pub(crate) fn local_diffuse_field_model(
        &self,
    ) -> Option<&std::sync::Arc<crate::diffuse_field::LocalDiffuseField>> {
        self.local_diffuse_field_model.as_ref()
    }
    /// Select the already-prepared raw or diffuse-field-equalized HRTF bank.
    /// Returns true when acoustic coefficients changed, so the engine can
    /// rebuild its native convolution banks before accepting the command.
    pub(crate) fn set_diffuse_field_enabled(&mut self, enabled: bool) -> Result<bool, String> {
        let per_source = enabled && self.per_source_diffuse_field_enabled;
        self.set_diffuse_field_mode(enabled, per_source)
    }

    /// Select raw, global diffuse-field, or per-channel/object local
    /// diffuse-field preparation atomically. Per-source selection requires
    /// global diffuse-field tuning and falls back to the global bank for
    /// assets whose measured grid is too small for a local estimate.
    pub(crate) fn set_diffuse_field_mode(
        &mut self,
        enabled: bool,
        per_source: bool,
    ) -> Result<bool, String> {
        if enabled && !self.diffuse_field_chain_ready() {
            return Err(
                "HRTF asset has no precomputed diffuseFieldFilter; re-import or regenerate it before enabling diffuse-field tuning"
                    .into(),
            );
        }
        if enabled && per_source && self.diffuse_field_provenance.may_apply_residual() {
            // Direction-local coefficients are prepared only when this mode is
            // requested. Default startup and every song-open path therefore pay
            // nothing for a feature that is off, while playback never designs
            // filters when a file is opened.
            self.prepare_local_diffuse_field()?;
            if let Some(companion) = self.speaker_set.as_deref_mut() {
                companion.prepare_local_diffuse_field()?;
            }
        }
        Ok(self.apply_diffuse_field_selection(enabled, enabled && per_source))
    }

    fn prepare_local_diffuse_field(&mut self) -> Result<(), String> {
        if !self.diffuse_field_provenance.may_apply_residual() {
            return Ok(());
        }
        if !self.local_diffuse_field_bank_ready() {
            let Some(filter) = self.diffuse_field_filter.clone() else {
                return Ok(());
            };
            let Some(model) = crate::diffuse_field::LocalDiffuseField::prepare(
                self.raw_cache.as_slice(),
                self.sample_rate,
                filter.as_ref(),
            )? else {
                return Ok(());
            };
            self.install_local_diffuse_field(std::sync::Arc::new(model), filter)?;
        }

        let Some(source_grid) = self.local_diffuse_field_grid.clone() else {
            return Ok(());
        };
        let Some(source_model) = self.local_diffuse_field_model.clone() else {
            return Ok(());
        };
        if let Some(companion) = self.speaker_set.as_deref_mut() {
            companion.prepare_local_diffuse_field_from(&source_grid, &source_model)?;
        }
        Ok(())
    }

    fn prepare_local_diffuse_field_from(
        &mut self,
        source_grid: &crate::directional::Grid,
        source_model: &std::sync::Arc<crate::diffuse_field::LocalDiffuseField>,
    ) -> Result<(), String> {
        if !self.diffuse_field_provenance.may_apply_residual()
            || self.local_diffuse_field_bank_ready()
        {
            return Ok(());
        }
        let Some(global_filter) = self.diffuse_field_filter.clone() else {
            return Ok(());
        };
        let projected_filters = self
            .raw_cache
            .iter()
            .map(|ir| {
                source_grid
                    .local_diffuse_field_filter(ir.azimuth, ir.elevation)
                    .ok_or_else(|| {
                        format!(
                            "dense local diffuse-field model has no filter for speaker direction {}/{}",
                            ir.azimuth, ir.elevation
                        )
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        let model = std::sync::Arc::new(source_model.project_filters(projected_filters)?);
        self.install_local_diffuse_field(model, global_filter)
    }

    fn install_local_diffuse_field(
        &mut self,
        model: std::sync::Arc<crate::diffuse_field::LocalDiffuseField>,
        filter: std::sync::Arc<crate::diffuse_field::Filter>,
    ) -> Result<(), String> {
        let cache = std::sync::Arc::new(model.apply_to_bank(self.raw_cache.as_slice())?);
        let grid = self
            .raw_directional_grid
            .clone()
            .with_post_interpolation_local_diffuse_field(
                self.raw_cache.clone(),
                model.clone(),
                filter,
            )?;
        self.local_diffuse_field_cache = Some(cache);
        self.local_diffuse_field_grid = Some(grid);
        self.local_diffuse_field_model = Some(model);
        Ok(())
    }

    fn diffuse_field_bank_ready(&self) -> bool {
        !self.diffuse_field_provenance.may_apply_residual()
            || (self.diffuse_field_cache.is_some()
                && self.diffuse_field_grid.is_some()
                && self.diffuse_field_filter.is_some())
    }

    fn local_diffuse_field_bank_ready(&self) -> bool {
        !self.diffuse_field_provenance.may_apply_residual()
            || (self.local_diffuse_field_cache.is_some()
                && self.local_diffuse_field_grid.is_some()
                && self.local_diffuse_field_model.is_some())
    }

    fn diffuse_field_chain_ready(&self) -> bool {
        self.diffuse_field_bank_ready()
            && self
                .speaker_set
                .as_deref()
                .is_none_or(NativeHrtfSet::diffuse_field_bank_ready)
    }

    fn local_diffuse_field_chain_ready(&self) -> bool {
        self.local_diffuse_field_bank_ready()
            && self
                .speaker_set
                .as_deref()
                .is_none_or(NativeHrtfSet::local_diffuse_field_bank_ready)
    }

    fn active_diffuse_field_selection(&self) -> DiffuseFieldSelection {
        if !self.diffuse_field_provenance.may_apply_residual() {
            DiffuseFieldSelection::Off
        } else if self.diffuse_field_enabled {
            if self.per_source_diffuse_field_enabled && self.local_diffuse_field_chain_ready() {
                DiffuseFieldSelection::PerSource
            } else {
                DiffuseFieldSelection::Global
            }
        } else {
            DiffuseFieldSelection::Off
        }
    }

    fn apply_diffuse_field_selection(&mut self, enabled: bool, per_source: bool) -> bool {
        let previous = self.active_diffuse_field_selection();
        self.diffuse_field_enabled = enabled;
        self.per_source_diffuse_field_enabled = enabled && per_source;
        let next = self.active_diffuse_field_selection();
        let acoustic_change = previous != next;
        if acoustic_change {
            match next {
                DiffuseFieldSelection::Off => {
                    self.cache = self.raw_cache.clone();
                    self.directional_grid = self.raw_directional_grid.clone();
                }
                DiffuseFieldSelection::Global => {
                    self.cache = self
                        .diffuse_field_cache
                        .clone()
                        .expect("diffuse-field cache checked before selection");
                    self.directional_grid = self
                        .diffuse_field_grid
                        .clone()
                        .expect("diffuse-field grid checked before selection");
                }
                DiffuseFieldSelection::PerSource => {
                    self.cache = self
                        .local_diffuse_field_cache
                        .clone()
                        .expect("local diffuse-field cache checked before selection");
                    self.directional_grid = self
                        .local_diffuse_field_grid
                        .clone()
                        .expect("local diffuse-field grid checked before selection");
                }
            }
            self.preparation_id = Self::next_preparation_id();
            self.speaker_prepared.clear();
            self.prepared.clear();
            self.shared_depth = None;
        }
        let mut companion_changed = false;
        if let Some(companion) = self.speaker_set.as_deref_mut() {
            companion_changed =
                companion.apply_diffuse_field_selection(enabled, enabled && per_source);
        }
        acoustic_change || companion_changed
    }

    #[cfg(test)]
    pub(crate) fn remove_diffuse_field_bank_for_test(&mut self) {
        self.diffuse_field_filter = None;
        self.local_diffuse_field_cache = None;
        self.local_diffuse_field_grid = None;
        self.local_diffuse_field_model = None;
    }
    pub(crate) fn preparation_snapshot(&self) -> std::sync::Arc<Self> {
        type Cache = std::collections::HashMap<u64, std::sync::Weak<NativeHrtfSet>>;
        static CACHE: std::sync::OnceLock<std::sync::Mutex<Cache>> = std::sync::OnceLock::new();
        let mut cache = CACHE
            .get_or_init(|| std::sync::Mutex::new(Cache::new()))
            .lock()
            .unwrap();
        if let Some(snapshot) = cache
            .get(&self.preparation_id)
            .and_then(std::sync::Weak::upgrade)
        {
            return snapshot;
        }
        cache.retain(|_, value| value.strong_count() > 0);
        // Directional preparation does not use the legacy prepared banks.
        // Share immutable measurements and omit those large spectral copies.
        let snapshot = std::sync::Arc::new(Self {
            preparation_id: self.preparation_id,
            covariance_extent: self.covariance_extent,
            historical_interpolation: self.historical_interpolation,
            mobile_direct_only: self.mobile_direct_only,
            spatial_cues: self.spatial_cues,
            spatial_cue_gain: self.spatial_cue_gain,
            spatial_cue_window: self.spatial_cue_window,
            spatial_cue_motion: self.spatial_cue_motion,
            spatial_cues_active: self.spatial_cues_active,
            shared_depth_enabled: self.shared_depth_enabled,
            shared_reference_enabled: self.shared_reference_enabled,
            speaker_tap_floor: self.speaker_tap_floor,
            shared_clarity_enabled: self.shared_clarity_enabled,
            shared_depth: self.shared_depth.clone(),
            diffuse_references: self.diffuse_references.clone(),
            raw_cache: self.raw_cache.clone(),
            raw_directional_grid: self.raw_directional_grid.clone(),
            diffuse_field_cache: self.diffuse_field_cache.clone(),
            diffuse_field_grid: self.diffuse_field_grid.clone(),
            diffuse_field_filter: self.diffuse_field_filter.clone(),
            local_diffuse_field_cache: self.local_diffuse_field_cache.clone(),
            local_diffuse_field_grid: self.local_diffuse_field_grid.clone(),
            local_diffuse_field_model: self.local_diffuse_field_model.clone(),
            diffuse_field_source_sha256: self.diffuse_field_source_sha256.clone(),
            diffuse_field_enabled: self.diffuse_field_enabled,
            per_source_diffuse_field_enabled: self.per_source_diffuse_field_enabled,
            diffuse_field_provenance: self.diffuse_field_provenance,
            front_ear_isolation: self.front_ear_isolation,
            cinema: self.cinema.clone(),
            room_profile: self.room_profile.clone(),
            speaker_prepared: Default::default(),
            sample_rate: self.sample_rate,
            subject_id: self.subject_id.clone(),
            complete_subject: self.complete_subject,
            positions: self.positions.clone(),
            cache: self.cache.clone(),
            directional_grid: self.directional_grid.clone(),
            speaker_set: None,
            prepared: Default::default(),
        });
        cache.insert(self.preparation_id, std::sync::Arc::downgrade(&snapshot));
        snapshot
    }
    pub fn simulation_shape(&self) -> (usize, usize, usize) {
        (
            self.positions.len(),
            self.cache
                .iter()
                .map(|ir| ir.dry.len() / 2)
                .max()
                .unwrap_or(0),
            self.cache
                .iter()
                .map(|ir| ir.wet.len() / 2)
                .max()
                .unwrap_or(0),
        )
    }
    /// Deterministic, non-musical coefficients used only in offline load tests.
    /// No source recording or user HRIR data is stored or required.
    pub fn synthetic(directions: usize, dry_len: usize, wet_len: usize) -> Result<Self, String> {
        if directions == 0
            || directions > 4096
            || dry_len == 0
            || dry_len > 131072
            || wet_len > 262144
            || directions.saturating_mul(dry_len + wet_len) > 16_000_000
        {
            return Err("synthetic HRTF workload exceeds safe limits".into());
        }
        let mut cache = Vec::new();
        let mut positions = Vec::new();
        for i in 0..directions {
            let azimuth = i as f64 * 137.507764 % 360.0 - 180.0;
            let elevation = if directions == 1 {
                0.0
            } else {
                ((1.0 - 2.0 * (i as f64 + 0.5) / directions as f64).asin()).to_degrees()
            };
            let make = |len: usize| {
                (0..len * 2)
                    .map(|j| {
                        let n = j % len;
                        let sign = if (j
                            .wrapping_mul(1664525)
                            .wrapping_add(i.wrapping_mul(1013904223)))
                            & 8
                            == 0
                        {
                            1.0
                        } else {
                            -1.0
                        };
                        sign * 0.015 * (-5.0 * n as f32 / len as f32).exp()
                    })
                    .collect()
            };
            positions.push(Position {
                azimuth,
                elevation,
                dry: String::new(),
                wet: String::new(),
            });
            cache.push(StereoIr {
                azimuth,
                elevation,
                dry: make(dry_len),
                wet: if wet_len == 0 {
                    vec![0.0; 2]
                } else {
                    make(wet_len)
                },
            });
        }
        let raw_cache = std::sync::Arc::new(cache);
        let raw_directional_grid = crate::directional::Grid::new(&raw_cache);
        let provenance = if directions >= 8 {
            crate::diffuse_field::Provenance::NotEqualized
        } else {
            crate::diffuse_field::Provenance::PublisherEqualized
        };
        let diffuse_field_source_sha256 = provenance
            .may_apply_residual()
            .then(|| prepared_hrtf_source_sha256(&raw_cache, 48_000, false));
        let mut equalized = (*raw_cache).clone();
        let filter = if provenance.may_apply_residual() {
            Some(std::sync::Arc::new(
                crate::diffuse_field::equalize_bank(&mut equalized, 48_000, provenance)?.filter,
            ))
        } else {
            None
        };
        let diffuse_field_cache = Some(std::sync::Arc::new(equalized));
        let diffuse_field_grid = if provenance.may_apply_residual() {
            Some(
                raw_directional_grid
                    .clone()
                    .with_post_interpolation_diffuse_field_filter(
                        raw_cache.clone(),
                        filter.as_ref().unwrap().clone(),
                    )?,
            )
        } else {
            Some(raw_directional_grid.clone())
        };
        Ok(Self {
            preparation_id: Self::next_preparation_id(),
            covariance_extent: true,
            historical_interpolation: false,
            mobile_direct_only: false,
            spatial_cues: false,
            spatial_cue_gain: 1.0,
            spatial_cue_window: Default::default(),
            spatial_cue_motion: Default::default(),
            spatial_cues_active: false,
            shared_depth_enabled: false,
            shared_reference_enabled: false,
            speaker_tap_floor: 0,
            shared_clarity_enabled: false,
            shared_depth: None,
            diffuse_references: Default::default(),
            raw_cache: raw_cache.clone(),
            raw_directional_grid: raw_directional_grid.clone(),
            diffuse_field_cache,
            diffuse_field_grid,
            diffuse_field_filter: filter,
            local_diffuse_field_cache: None,
            local_diffuse_field_grid: None,
            local_diffuse_field_model: None,
            diffuse_field_source_sha256,
            diffuse_field_enabled: false,
            per_source_diffuse_field_enabled: false,
            diffuse_field_provenance: provenance,
            front_ear_isolation: false,
            cinema: crate::cinema::Settings::default(),
            room_profile: None,
            speaker_prepared: Default::default(),
            sample_rate: 48000,
            subject_id: Some("performance-synthetic".into()),
            complete_subject: true,
            positions: std::sync::Arc::new(positions),
            directional_grid: raw_directional_grid,
            cache: raw_cache,
            speaker_set: None,
            prepared: Default::default(),
        })
    }

    fn direction_key(azimuth: f64, elevation: f64) -> (i32, i32) {
        (
            (azimuth * 1000.0).round() as i32,
            (elevation * 1000.0).round() as i32,
        )
    }

    pub fn load_calibrated(manifest_path: &Path) -> Result<Self, String> {
        Self::load_calibrated_policy(manifest_path, true, false, true, None)
    }

    #[cfg(test)]
    pub(crate) fn load_without_shared_clarity(manifest_path: &Path) -> Result<Self, String> {
        // Diagnostic raw-comparison loads intentionally bypass shared clarity;
        // precomputed DFE coefficients target the production clarity output.
        Self::load_calibrated_policy(manifest_path, false, false, false, None)
    }

    #[cfg(test)]
    pub(crate) fn shared_clarity_active(&self) -> bool {
        self.shared_clarity_enabled
    }

    /// Compute a portable coefficient object for an HRTF asset maintainer.
    ///
    /// Playback loaders read this object from the manifest and never call this
    /// routine. It operates on transfer-function measurements, not programme
    /// audio, and stores no song or PCM cache.
    pub fn precompute_diffuse_field_filter(
        manifest_path: &Path,
    ) -> Result<serde_json::Value, String> {
        let set = Self::load_calibrated_policy(manifest_path, true, true, true, None)?;
        let filter = set
            .diffuse_field_filter()
            .ok_or("publisher-equalized HRTF does not need an additional diffuse-field filter")?;
        let source_sha256 = set
            .diffuse_field_source_sha256
            .as_deref()
            .ok_or("HRTF source digest was not prepared")?;
        let (left, right) = filter.taps_pair();
        Ok(serde_json::json!({
            "schemaVersion": 1,
            "method": crate::diffuse_field::ALGORITHM,
            "sampleRate": set.sample_rate,
            "taps": crate::diffuse_field::FILTER_TAPS,
            "sourceSha256": source_sha256,
            "filterSha256": diffuse_field_filter_sha256(filter, crate::diffuse_field::ALGORITHM),
            "left": left,
            "right": right,
        }))
    }

    /// Persist a precomputed coefficient object into a personal or bundled
    /// HRTF manifest. Call this from an import/asset-preparation operation,
    /// never from the playback-open path.
    pub fn write_precomputed_diffuse_field_filter(manifest_path: &Path) -> Result<(), String> {
        let filter = Self::precompute_diffuse_field_filter(manifest_path)?;
        let raw = read(manifest_path).map_err(|error| error.to_string())?;
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&raw).map_err(|error| error.to_string())?;
        let processing = manifest
            .get_mut("processing")
            .and_then(serde_json::Value::as_object_mut)
            .ok_or("HRTF manifest has no processing object")?;
        let field = processing
            .entry("diffuseField")
            .or_insert_with(|| {
                serde_json::json!({
                    "state": "unverified",
                    "preparation": "none",
                    "method": null,
                    "perEar": true
                })
            })
            .as_object_mut()
            .ok_or("HRTF manifest has invalid diffuseField metadata")?;
        field.insert("preparation".into(), serde_json::json!(crate::diffuse_field::ALGORITHM));
        field.insert("method".into(), serde_json::json!(crate::diffuse_field::ALGORITHM));
        field.insert("perEar".into(), serde_json::json!(true));
        processing.insert("diffuseFieldFilter".into(), filter);
        let mut encoded =
            serde_json::to_vec_pretty(&manifest).map_err(|error| error.to_string())?;
        encoded.push(b'\n');
        write_file_atomically(manifest_path, &encoded)
    }

    fn load_calibrated_policy(
        manifest_path: &Path,
        apply_clarity: bool,
        compute_diffuse_field_filter: bool,
        load_precomputed_diffuse_field: bool,
        shared_diffuse_field_reference: Option<[f64; 2]>,
    ) -> Result<Self, String> {
        let manifest: Manifest =
            serde_json::from_slice(&read(manifest_path).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())?;
        if manifest.subject_id.as_deref() == Some("apple-public-hrtfhq")
            && !matches!(manifest.measured_response_version, Some(1 | 2 | 3))
        {
            return Err("Measured response profile version missing or unsupported".into());
        }
        if let Some(version) = manifest.measured_response_version {
            if !matches!(version, 1 | 2 | 3)
                || manifest.shared_depth_version != (version >= 2).then_some(1)
                || manifest.shared_clarity_version != (version == 3).then_some(1)
                || manifest.calibration_version.is_some()
                || manifest.subject_id.as_deref() != Some("apple-public-hrtfhq")
                || manifest.complete_subject != Some(true)
                || manifest.sample_rate != 48000
                || !manifest.processing.calibrated
                || !manifest.processing.preserve_measurements
                || manifest.processing.historical_interpolation
                || manifest.processing.mobile_direct_only
                || manifest.processing.spatial_cues
                || manifest.processing.front_ear_isolation
                || manifest.processing.historical_interpolation_mode.is_some()
            {
                return Err("Measured response profile must preserve its calibrated transfer without KU100 processing".into());
            }
        }
        if manifest.shared_clarity_version.is_some()
            && manifest.measured_response_version != Some(3)
        {
            return Err(format!(
                "{}: incompatible response family",
                crate::shared_clarity::PROFILE_MARKER
            ));
        }
        if !manifest.processing.spatial_cue_gain.is_finite()
            || manifest.processing.spatial_cue_gain <= 0.0
            || manifest.processing.spatial_cue_gain > 1.0
        {
            return Err("spatialCueGain must be finite and in (0, 1]".into());
        }
        if manifest.processing.historical_interpolation
            && (!manifest.processing.calibrated
                || !matches!(manifest.calibration_version, Some(4 | 5))
                || manifest.processing.mobile_direct_only
                || manifest.subject_id.as_deref().is_some_and(|s| s != "ku100"))
        {
            return Err(
                "historical interpolation requires a calibrated v4/v5 non-mobile KU100 pack".into(),
            );
        }
        let waveform_interpolation =
            match manifest.processing.historical_interpolation_mode.as_deref() {
                None | Some("spectral") => false,
                Some("aligned-waveform" | "aligned-pairwise")
                    if manifest.processing.historical_interpolation =>
                {
                    true
                }
                _ => return Err(
                    "Unsupported historicalInterpolationMode or missing historicalInterpolation"
                        .into(),
                ),
            };
        let raw_ku100 = manifest.subject_id.as_deref() == Some("ku100")
            && manifest.calibration_version == Some(0)
            && !manifest.processing.calibrated
            && manifest.processing.preserve_measurements;
        let personal_sofa = manifest.personal_sofa_version == Some(1)
            && manifest.complete_subject == Some(true)
            && manifest.processing.preserve_measurements
            && manifest
                .subject_id
                .as_deref()
                .is_some_and(|s| s.starts_with("personal-"));
        let parametric = manifest.parametric_hrtf_version == Some(1)
            && manifest.complete_subject == Some(true)
            && manifest.processing.preserve_samples
            && manifest
                .subject_id
                .as_deref()
                .is_some_and(|s| s.starts_with("personal-"));
        if !raw_ku100
            && !personal_sofa
            && !parametric
            && !matches!(manifest.measured_response_version, Some(1 | 2 | 3))
            && (manifest.calibration_version.unwrap_or(0) < 4 || !manifest.processing.calibrated)
        {
            return Err("native object renderer requires calibrated HRTF v4".into());
        }
        let is_dense_ku100 = manifest.positions.len() == 61;
        let complete_subject = manifest.complete_subject == Some(true);
        if !is_dense_ku100 && !complete_subject {
            return Err("native object renderer requires a complete-subject HRTF or the calibrated KU100 dense set".into());
        }
        if manifest.positions.is_empty() {
            return Err("HRTF manifest has no positions".into());
        }
        let diffuse_field_provenance = manifest_diffuse_field_provenance(&manifest)?;
        let root = manifest_path
            .parent()
            .ok_or("manifest has no parent directory")?
            .to_path_buf();
        let mut cache = manifest
            .positions
            .iter()
            .map(|position| {
                Ok(StereoIr {
                    azimuth: position.azimuth,
                    elevation: position.elevation,
                    dry: read_packed_f32(&root.join(&position.dry))?,
                    wet: read_packed_f32(&root.join(&position.wet))?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if manifest.measured_response_version.is_some()
            && cache.iter().any(|ir| {
                ir.dry.len() != 1024
                    || ir.wet != ir.dry
                    || ir.dry.iter().any(|sample| !sample.is_finite())
            })
        {
            return Err("Invalid measured response samples".into());
        }
        if manifest.processing.mobile_direct_only
            && (!raw_ku100
                || !complete_subject
                || cache.len() != 128
                || cache
                    .iter()
                    .any(|ir| ir.dry.len() != 512 || ir.wet.iter().any(|x| *x != 0.0)))
        {
            return Err(
                "mobile direct-only KU100 requires 128 original 256-tap HRIRs and zero wet data"
                    .into(),
            );
        }
        // Validate the original measurement layout first. The versioned
        // presentation acts only on preparation copies, exactly once per load.
        let shared_clarity_enabled = apply_clarity && manifest.shared_clarity_version == Some(1);
        let preparation_declared = manifest
            .processing
            .diffuse_field
            .as_ref()
            .is_some_and(|field| field.preparation.is_sda());
        let has_precomputed_filter = manifest.processing.diffuse_field_filter.is_some();
        let diffuse_field_source_sha256 = (diffuse_field_provenance.may_apply_residual()
            && (compute_diffuse_field_filter
                || (load_precomputed_diffuse_field
                    && (has_precomputed_filter || preparation_declared))))
            .then(|| {
                prepared_hrtf_source_sha256(
                    &cache,
                    manifest.sample_rate,
                    shared_clarity_enabled,
                )
            });
        if shared_clarity_enabled {
            crate::shared_clarity::apply_bank(&mut cache)?;
        }
        // Dense grids omit some physical speaker anchors (e.g. +/-45 degrees
        // overhead). Keep the matching standard set as their fallback. Load it
        // after the primary bank has produced its diffuse-field reference so
        // both libraries share one 1 kHz per-ear target.
        let speaker_set_name = match root.file_name().and_then(|name| name.to_str()) {
            Some("hrtf-dense") => Some("hrtf"),
            Some("hrtf-ku100-reference-dense") => Some("hrtf-ku100-reference"),
            Some("hrtf-dense-raw") => Some("hrtf-raw"),
            Some(name)
                if name.ends_with("-dense")
                    && (name.starts_with("hrtf-h") || name == "hrtf-d2-dense") =>
            {
                name.strip_suffix("-dense")
            }
            _ => None,
        }
        .map(str::to_owned);
        // KU100 is a complete dummy-head measurement set, not an individual
        // subject profile. Its measured pinna notches remain valid at both the
        // standard and dense resolutions, but a time-domain mix of adjacent
        // directions can still cancel a narrow-band moving source. Keep the
        // guard available for every calibrated KU100 set; it only takes over
        // after the interpolated response has already collapsed. The original
        // dense KU100 manifest predates `subjectId`, so retain its established
        // 61-point fallback until that provenance is added to the asset.
        let ku100_notch_guard = manifest.subject_id.as_deref() == Some("ku100")
            || (is_dense_ku100 && manifest.subject_id.is_none());
        let build_grid = |bank: &[StereoIr]| -> Result<crate::directional::Grid, String> {
            let mut grid = crate::directional::Grid::new_with_notch_guard(bank, ku100_notch_guard)
                .with_historical_interpolation(bank, manifest.processing.historical_interpolation);
            if manifest.measured_response_version.is_some()
                || manifest.processing.historical_interpolation_mode.as_deref()
                    == Some("aligned-pairwise")
            {
                grid = grid.with_consistent_waveform_interpolation();
            } else if waveform_interpolation {
                grid = grid.with_aligned_waveform_interpolation();
            }
            if let Some(file) = &manifest.triangle_support_file {
                let relative = std::path::Path::new(file);
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|c| !matches!(c, std::path::Component::Normal(_)))
                {
                    return Err("Triangle support path must stay within asset directory".into());
                }
                grid = grid.with_triangle_support(&root.join(relative), bank)?;
            }
            Ok(grid)
        };
        let raw_directional_grid = build_grid(&cache)?;
        let raw_cache = std::sync::Arc::new(cache);
        let (diffuse_field_cache, diffuse_field_grid, diffuse_field_filter) =
            if diffuse_field_provenance.may_apply_residual() {
                if compute_diffuse_field_filter {
                    let mut equalized_cache = (*raw_cache).clone();
                    let report = crate::diffuse_field::equalize_bank_to_reference(
                        &mut equalized_cache,
                        manifest.sample_rate,
                        diffuse_field_provenance,
                        shared_diffuse_field_reference,
                    )?;
                    let filter = std::sync::Arc::new(report.filter);
                    let cache = std::sync::Arc::new(equalized_cache);
                    let grid = raw_directional_grid
                        .clone()
                        .with_post_interpolation_diffuse_field_filter(
                            raw_cache.clone(),
                            filter.clone(),
                        )?;
                    (Some(cache), Some(grid), Some(filter))
                } else if load_precomputed_diffuse_field
                    && (has_precomputed_filter || preparation_declared)
                {
                    let filter = precomputed_diffuse_field_filter(
                        &manifest,
                        diffuse_field_provenance,
                        diffuse_field_source_sha256
                            .as_deref()
                            .ok_or("diffuse-field source digest was not prepared")?,
                    )?
                    .ok_or("diffuseFieldFilter is missing")?;
                    let filter = if let Some(reference) = shared_diffuse_field_reference {
                        std::sync::Arc::new(
                            crate::diffuse_field::rescale_filter_to_reference(
                                raw_cache.as_slice(),
                                manifest.sample_rate,
                                filter.as_ref(),
                                reference,
                            )?,
                        )
                    } else {
                        filter
                    };
                    let mut equalized_cache = (*raw_cache).clone();
                    crate::diffuse_field::apply_precomputed_filter(
                        &mut equalized_cache,
                        manifest.sample_rate,
                        diffuse_field_provenance,
                        &filter,
                    )?;
                    let cache = std::sync::Arc::new(equalized_cache);
                    let grid = raw_directional_grid
                        .clone()
                        .with_post_interpolation_diffuse_field_filter(
                            raw_cache.clone(),
                            filter.clone(),
                        )?;
                    (Some(cache), Some(grid), Some(filter))
                } else {
                    // Legacy and third-party manifests without prepared
                    // coefficients can still play the raw bank. Enabling DFE
                    // rejects the missing bank without mutating any state.
                    (None, None, None)
                }
            } else {
                if load_precomputed_diffuse_field
                    && (has_precomputed_filter || preparation_declared)
                {
                    precomputed_diffuse_field_filter(&manifest, diffuse_field_provenance, "")?;
                }
                (None, None, None)
            };
        let diffuse_field_reference = if speaker_set_name.is_some() {
            diffuse_field_filter
                .as_deref()
                .map(|filter| {
                    crate::diffuse_field::filter_reference_1khz(
                        raw_cache.as_slice(),
                        manifest.sample_rate,
                        filter,
                    )
                })
                .transpose()?
        } else {
            None
        };
        let speaker_set = speaker_set_name
            .as_deref()
            .map(|name| {
                let parent = root.parent().ok_or("HRTF asset root has no parent")?;
                Self::load_calibrated_policy(
                    &parent.join(name).join("hrtf-set.json"),
                    apply_clarity,
                    compute_diffuse_field_filter,
                    load_precomputed_diffuse_field,
                    diffuse_field_reference,
                )
                .map(Box::new)
            })
            .transpose()?;
        if let Some(companion) = &speaker_set {
            if companion.shared_clarity_enabled != shared_clarity_enabled {
                return Err(format!(
                    "{}: dense/fallback policy mismatch",
                    crate::shared_clarity::PROFILE_MARKER
                ));
            }
            if companion.diffuse_field_provenance != diffuse_field_provenance {
                return Err("dense/fallback diffuse-field provenance mismatch".into());
            }
        }
        Ok(Self {
            preparation_id: Self::next_preparation_id(),
            covariance_extent: true,
            historical_interpolation: manifest.processing.historical_interpolation,
            mobile_direct_only: manifest.processing.mobile_direct_only,
            spatial_cues: manifest.processing.spatial_cues,
            spatial_cue_gain: manifest.processing.spatial_cue_gain,
            spatial_cue_window: manifest.processing.spatial_cue_window,
            spatial_cue_motion: manifest.processing.spatial_cue_motion,
            spatial_cues_active: false,
            shared_depth_enabled: manifest.shared_depth_version == Some(1),
            shared_reference_enabled: manifest.shared_reference_version == Some(1),
            speaker_tap_floor: 0,
            shared_clarity_enabled,
            shared_depth: None,
            diffuse_references: Default::default(),
            raw_cache: raw_cache.clone(),
            raw_directional_grid: raw_directional_grid.clone(),
            diffuse_field_cache,
            diffuse_field_grid,
            diffuse_field_filter,
            local_diffuse_field_cache: None,
            local_diffuse_field_grid: None,
            local_diffuse_field_model: None,
            diffuse_field_source_sha256,
            diffuse_field_enabled: false,
            per_source_diffuse_field_enabled: false,
            diffuse_field_provenance,
            front_ear_isolation: manifest.processing.front_ear_isolation,
            cinema: crate::cinema::Settings::default(),
            room_profile: None,
            speaker_prepared: std::collections::HashMap::new(),
            sample_rate: manifest.sample_rate,
            subject_id: manifest.subject_id,
            complete_subject,
            positions: std::sync::Arc::new(manifest.positions),
            directional_grid: raw_directional_grid,
            cache: raw_cache,
            speaker_set,
            prepared: std::collections::HashMap::new(),
        })
    }

    pub fn nearest(&self, azimuth: f64, elevation: f64) -> Result<StereoIr, String> {
        let target = unit(azimuth, elevation);
        let (index, position) = self
            .positions
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                dot(unit(a.azimuth, a.elevation), target)
                    .total_cmp(&dot(unit(b.azimuth, b.elevation), target))
            })
            .ok_or("HRTF set is empty")?;
        let mut cached = self
            .cache
            .get(index)
            .ok_or("HRTF cache is missing a manifest position")?
            .clone();
        cached.azimuth = position.azimuth;
        cached.elevation = position.elevation;
        Ok(cached)
    }

    /// A dense HRTF grid may omit some layout anchors. Speaker buses must use
    /// its calibrated measurement where one exists, rather than silently
    /// substituting the coarser companion set used only for absent anchors.
    pub fn has_exact_measurement(&self, azimuth: f64, elevation: f64) -> bool {
        let key = Self::direction_key(azimuth, elevation);
        self.positions
            .iter()
            .any(|position| Self::direction_key(position.azimuth, position.elevation) == key)
    }

    fn speaker_ir(&self, azimuth: f64, elevation: f64) -> Result<StereoIr, String> {
        if self.has_exact_measurement(azimuth, elevation) {
            return self.nearest(azimuth, elevation);
        }
        if let Some(companion) = self
            .speaker_set
            .as_deref()
            .filter(|set| set.has_exact_measurement(azimuth, elevation))
        {
            return companion.nearest(azimuth, elevation);
        }
        let measured_lower = self.uses_shared_measured_response()
            && elevation < 0.0
            && self.positions.iter().any(|p| p.elevation <= elevation);
        if (self.historical_interpolation && self.spatial_cues_active) || measured_lower {
            // Neither bank contains this physical speaker direction. A horizontal
            // companion must not flatten a lower speaker when the selected field
            // already measures that hemisphere. Use that field's own interpolator;
            // exact primary/companion anchors and other measured directions retain
            // their existing priority. No KU100 response is added to HRTFHQ.
            // Bundled cues add their own separate residual, so no legacy wet IR
            // is replaced or synthesized by this dry-response interpolation.
            let (mut left, right) =
                self.directional_grid
                    .interpolate(&self.cache, azimuth, elevation);
            left.extend_from_slice(&right);
            // A measured-only response has zero *residual*, represented by
            // room == dry. Zero room samples would instead subtract `wet`
            // times the direct HRIR in cinema::mix when the shared fixed
            // reflection bank is enabled (0.96 * dry at wet=0.04).
            // Keep the historical KU100 room/cue recipe unchanged.
            let wet = if measured_lower {
                left.clone()
            } else {
                vec![0.0; left.len()]
            };
            return Ok(StereoIr {
                azimuth,
                elevation,
                dry: left,
                wet,
            });
        }
        self.speaker_set
            .as_deref()
            .unwrap_or(self)
            .nearest(azimuth, elevation)
    }

    pub fn directional_dry(
        &self,
        direction: crate::directional::Direction,
        layout: crate::vbap::LayoutId,
        gains: [f32; crate::vbap::MAX_BUS_COUNT],
        amounts: [f32; crate::vbap::MAX_BUS_COUNT],
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        self.directional_dry_length(
            direction,
            layout,
            gains,
            amounts,
            self.speaker_filter_len() + crate::convolution::DEFAULT_PARTITION,
        )
    }
    pub fn directional_filter_len(&self) -> usize {
        let base = self
            .cache
            .iter()
            .map(|ir| ir.dry.len() / 2)
            .max()
            .unwrap_or(512)
            + crate::directional::INTERPOLATION_TAIL;
        let calibration = if self.cinema.enabled {
            self.cinema
                .speakers
                .values()
                .map(|s| {
                    (s.delay_ms * 48.0).round() as usize
                        + if s.low_db != 0.0 || s.high_db != 0.0 {
                            2048
                        } else {
                            0
                        }
                })
                .max()
                .unwrap_or(0)
        } else {
            0
        };
        // 10 ms is ample for the 1.5 kHz background pole to reach its explicit
        // 1e-20 zero threshold. The base includes alignment and bandlimited
        // fractional-delay support so shifted HRIR tails remain intact.
        let direct = base + 127;
        let direct = if self.covariance_extent && self.uses_shared_measured_response() {
            direct.max(crate::object_extent::TAPS)
        } else {
            direct
        };
        direct + calibration + self.output_max_delay() + 480
    }
    fn diffuse_reference(
        &self,
        direction: crate::directional::Direction,
        layout: crate::vbap::LayoutId,
    ) -> Result<f64, String> {
        let key = (
            std::sync::Arc::as_ptr(&self.cache) as usize,
            layout.as_str(),
            direction.horizontal_only,
        );
        let prepared = self.diffuse_references.lock().unwrap().get(&key).cloned();
        let field = if let Some(prepared) = prepared {
            prepared
        } else {
            let solver = crate::vbap::VbapSolver::with_layout(layout);
            let basis = crate::vbap::speakers(layout)
                .iter()
                .map(|speaker| self.nearest(speaker.azimuth as f64, speaker.elevation as f64))
                .collect::<Result<Vec<_>, _>>()?;
            let count = basis.len();
            let mut gram = vec![vec![0.; count]; count];
            for a in 0..count {
                for b in 0..=a {
                    let energy = basis[a]
                        .dry
                        .iter()
                        .zip(&basis[b].dry)
                        .map(|(x, y)| f64::from(*x) * f64::from(*y))
                        .sum::<f64>();
                    gram[a][b] = energy;
                    gram[b][a] = energy;
                }
            }
            let energies = self
                .cache
                .iter()
                .map(|ir| {
                    let (az, el) = (ir.azimuth.to_radians(), ir.elevation.to_radians());
                    let position = if ir.elevation.abs() == 90. {
                        [0., 0., ir.elevation.signum() as f32]
                    } else {
                        [
                            (-az.sin() * el.cos()) as f32,
                            (az.cos() * el.cos()) as f32,
                            el.sin() as f32,
                        ]
                    };
                    let gains = if direction.horizontal_only {
                        solver.pan_horizontal(position, 0.)
                    } else {
                        solver.pan(position, 0.)
                    };
                    let norm = gains[..count]
                        .iter()
                        .map(|g| f64::from(*g).powi(2))
                        .sum::<f64>();
                    let mut energy = 0.;
                    for a in 0..count {
                        for b in 0..count {
                            energy += f64::from(gains[a]) * f64::from(gains[b]) * gram[a][b];
                        }
                    }
                    if norm > 1e-20 {
                        (energy / norm).max(0.)
                    } else {
                        0.
                    }
                })
                .collect();
            let field = std::sync::Arc::new(energies);
            self.diffuse_references
                .lock()
                .unwrap()
                .entry(key)
                .or_insert(field)
                .clone()
        };
        let mut relative = crate::spatial::head_relative_adm(direction.position, direction.head);
        // Horizontal routes depend on bearing alone. A vertical ray has no
        // horizontal bus energy; treating that zero as a spherical anchor
        // would attenuate otherwise valid routes as they approach the pole.
        if direction.horizontal_only {
            relative[2] = 0.;
        }
        Ok(self
            .directional_grid
            .interpolate_reference(&field, relative))
    }

    pub fn directional_dry_compact(
        &self,
        direction: crate::directional::Direction,
        layout: crate::vbap::LayoutId,
        gains: [f32; crate::vbap::MAX_BUS_COUNT],
        amounts: [f32; crate::vbap::MAX_BUS_COUNT],
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        self.directional_dry_length(
            direction,
            layout,
            gains,
            amounts,
            self.directional_filter_len(),
        )
    }
    /// Prepare the moving-object filter without separate per-ear time-domain
    /// reconstruction or two forward transforms when the active grid already
    /// stores the exact response spectrum and no per-speaker or diffuse
    /// post-processing changes that response.
    pub(crate) fn directional_prepared_taps(
        &self,
        direction: crate::directional::Direction,
        layout: crate::vbap::LayoutId,
        gains: [f32; crate::vbap::MAX_BUS_COUNT],
        amounts: [f32; crate::vbap::MAX_BUS_COUNT],
    ) -> Result<Option<crate::convolution::PackedStereoTime>, String> {
        if self.front_ear_isolation || direction.diffuse != 0.0 || !direction.diffuse.is_finite() {
            return Ok(None);
        }
        let length = self.directional_filter_len();
        let norm = gains.iter().map(|gain| gain * gain).sum::<f32>().sqrt();
        let Some(weight) = self.direct_scalar_weight(layout, gains, amounts, norm) else {
            return Ok(None);
        };
        let Some(taps) = self.directional_grid.prepared_spectral_taps(
            direction,
            crate::convolution::DEFAULT_PARTITION,
            length,
            weight,
        ) else {
            return Ok(None);
        };
        Ok(Some(taps))
    }
    fn direct_scalar_weight(
        &self,
        layout: crate::vbap::LayoutId,
        gains: [f32; crate::vbap::MAX_BUS_COUNT],
        amounts: [f32; crate::vbap::MAX_BUS_COUNT],
        norm: f32,
    ) -> Option<f32> {
        if (self.cinema.enabled && !self.cinema.speakers.is_empty())
            || self.cinema.monitor.enabled
            || amounts.iter().any(|amount| *amount != 0.0)
        {
            return None;
        }
        let weight = if norm < 1e-8 {
            0.0
        } else {
            gains
                .iter()
                .take(crate::vbap::speakers(layout).len())
                .filter(|gain| **gain > 0.0)
                .map(|gain| gain * gain / norm)
                .sum::<f32>()
                * if self.cinema.enabled {
                    crate::cinema::db(self.cinema.direct_db)
                } else {
                    1.0
                }
        };
        Some(weight)
    }
    fn directional_dry_length(
        &self,
        direction: crate::directional::Direction,
        layout: crate::vbap::LayoutId,
        gains: [f32; crate::vbap::MAX_BUS_COUNT],
        amounts: [f32; crate::vbap::MAX_BUS_COUNT],
        length: usize,
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        let mut pair = if self.covariance_extent
            && self.uses_shared_measured_response()
            && self.sample_rate == 48000
            && direction.perceptual_width
            && (direction.width > 0.0 || direction.height > 0.0)
            && direction.diffuse == 0.0
            && !direction.horizontal_only
        {
            let prepared = crate::object_extent::prepare(direction, |p| {
                let relative = crate::spatial::adm_to_spherical(crate::spatial::head_relative_adm(
                    p,
                    direction.head,
                ));
                let (l, r) = self.directional_grid.interpolate(
                    &self.cache,
                    relative.azimuth as f64,
                    relative.elevation as f64,
                );
                [l, r]
            });
            // Keep the previous native footprint outside causal FIR support.
            // This guard observes coefficients only, never programme samples.
            if prepared.discarded_fraction.is_finite() && prepared.discarded_fraction <= 0.01 {
                let [l, r] = prepared.pair;
                (l, r)
            } else {
                self.directional_grid.footprint(&self.cache, direction)
            }
        } else {
            self.directional_grid.footprint(&self.cache, direction)
        };
        let mut output = (vec![0.0; length], vec![0.0; length]);
        let norm = gains.iter().map(|g| g * g).sum::<f32>().sqrt();
        if norm < 1e-8 {
            return Ok(output);
        }
        if direction.diffuse > 0.0 {
            // Interpolate the old calibration at measured directions instead
            // of changing its reference whenever the speaker triangulation
            // selects another diagonal. No source/PCM gain controller is used.
            let old_energy = self.diffuse_reference(direction, layout)?;
            let new_energy: f64 = pair
                .0
                .iter()
                .chain(&pair.1)
                .map(|v| (*v as f64).powi(2))
                .sum();
            if old_energy > 1e-20 && new_energy > 1e-20 {
                let scale = 1.0
                    + ((old_energy / new_energy).sqrt() as f32 - 1.0)
                        * direction.diffuse.clamp(0.0, 1.0);
                for v in pair.0.iter_mut().chain(&mut pair.1) {
                    *v *= scale;
                }
            }
        }
        if self.front_ear_isolation {
            let relative = crate::spatial::adm_to_spherical(crate::spatial::head_relative_adm(
                direction.position,
                direction.head,
            ));
            let extent = direction
                .width
                .max(direction.height)
                .max(direction.depth)
                .max(direction.diffuse);
            crate::front_ear::apply(
                &mut pair.0,
                &mut pair.1,
                relative.azimuth as f64,
                relative.elevation as f64,
                1.0 - extent.clamp(0.0, 1.0),
            );
        }
        // With no per-speaker processing all routes use the same dry pair.
        // Sum their scalar weights once instead of allocating/filtering a copy
        // for each speaker. Muting still reaches this path through `gains`.
        if let Some(weight) = self.direct_scalar_weight(layout, gains, amounts, norm) {
            for (out, input) in [(&mut output.0, pair.0), (&mut output.1, pair.1)] {
                for (a, b) in out.iter_mut().zip(input) {
                    *a = weight * b;
                }
            }
            return Ok(output);
        }
        for (bus, speaker) in crate::vbap::speakers(layout).iter().enumerate() {
            if gains[bus] <= 0.0 {
                continue;
            }
            let scaled = (
                pair.0
                    .iter()
                    .map(|x| {
                        x * if self.cinema.enabled {
                            crate::cinema::db(self.cinema.direct_db)
                        } else {
                            1.0
                        }
                    })
                    .collect(),
                pair.1
                    .iter()
                    .map(|x| {
                        x * if self.cinema.enabled {
                            crate::cinema::db(self.cinema.direct_db)
                        } else {
                            1.0
                        }
                    })
                    .collect(),
            );
            let calibrated = self.output_filter(
                speaker.name,
                layout.as_str(),
                self.cinema.calibrate(speaker.name, scaled)?,
            );
            // Preserve speaker mute/trim/focus controls after common object-level
            // calibration, without mixing their directional HRIRs into the PCM.
            let weight = gains[bus] * gains[bus] / norm;
            for (out, input) in [(&mut output.0, calibrated.0), (&mut output.1, calibrated.1)] {
                if amounts[bus] == 0.0 {
                    for (a, b) in out.iter_mut().zip(input) {
                        *a += weight * b;
                    }
                    continue;
                }
                let mut filter = crate::focus::BackgroundFilter::default();
                let active = input.len() + 512;
                for (a, b) in out
                    .iter_mut()
                    .take(active)
                    .zip(input.into_iter().chain(std::iter::repeat(0.0)))
                {
                    *a += weight * (b + (filter.process(b) - b) * amounts[bus]);
                }
            }
        }
        Ok(output)
    }

    pub fn configure_cinema(
        &mut self,
        settings: crate::cinema::Settings,
        profile: Option<std::sync::Arc<crate::cinema::RoomProfile>>,
    ) {
        self.preparation_id = Self::next_preparation_id();
        self.spatial_cues_active = false;
        self.shared_depth = None;
        if self.mobile_direct_only {
            self.cinema = crate::cinema::Settings::default();
            self.room_profile = None;
            self.speaker_prepared.clear();
            return;
        }
        self.cinema = settings.for_render();
        self.room_profile = profile;
        self.speaker_prepared.clear();
    }

    /// Fixed, explicitly opted-in short spatial cues are separate from user room
    /// simulation. Raw mobile HRIR/wet files remain pure direct/zero respectively.
    pub fn configure_spatial_cues(&mut self, layout: crate::vbap::LayoutId) -> Result<(), String> {
        let reference = crate::directional::Direction {
            perceptual_width: false,
            position: [0., 1., 0.],
            head: None,
            width: 0.,
            height: 0.,
            depth: 0.,
            diffuse: 0.,
            horizontal_only: false,
        };
        self.diffuse_reference(reference, layout)?;
        self.diffuse_reference(
            crate::directional::Direction {
                perceptual_width: false,
                horizontal_only: true,
                ..reference
            },
            layout,
        )?;
        self.preparation_id = Self::next_preparation_id();
        self.spatial_cues_active = false;
        self.shared_depth = if self.shared_depth_enabled
            && self.uses_shared_measured_response()
            && !self.cinema.enabled
            && !self.cinema.monitor.enabled
            && self.room_profile.is_none()
        {
            if self.shared_reference_enabled {
                crate::shared_depth::merged_bank(layout)?
            } else {
                crate::shared_depth::bank(layout)?
            }
        } else {
            None
        };
        self.speaker_prepared.clear();
        self.prepared.clear();
        if !self.spatial_cues {
            return Ok(());
        }
        self.cinema = crate::cinema::Settings::default();
        self.room_profile = None;
        if !(self.mobile_direct_only && self.subject_id.as_deref() == Some("ku100"))
            && !self.historical_interpolation
        {
            return Err(
                "bundled spatial cues require a direct KU100 or historical calibrated KU100 set"
                    .into(),
            );
        }
        if let Some(profile) =
            crate::spatial_cues::profile_with_window(layout, self.spatial_cue_window)?
        {
            self.cinema = crate::spatial_cues::settings();
            self.room_profile = Some(profile);
            self.spatial_cues_active = true;
        }
        self.speaker_prepared.clear();
        Ok(())
    }

    pub fn set_spatial_cue_gain(&mut self, gain: f32) -> Result<(), String> {
        if !gain.is_finite() || gain <= 0.0 || gain > 1.0 {
            return Err("invalid spatial cue gain".into());
        }
        self.spatial_cue_gain = gain;
        self.preparation_id = Self::next_preparation_id();
        self.speaker_prepared.clear();
        self.prepared.clear();
        Ok(())
    }

    pub fn spatial_cues_active(&self) -> bool {
        self.spatial_cues_active || self.shared_depth.is_some()
    }

    pub(crate) fn uses_shared_measured_response(&self) -> bool {
        self.subject_id.as_deref() == Some("apple-public-hrtfhq")
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_legacy_extent(&self) -> Self {
        let mut set = self.clone();
        set.covariance_extent = false;
        set.preparation_id = Self::next_preparation_id();
        set.speaker_prepared.clear();
        set.prepared.clear();
        set
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_without_shared_depth(&self) -> Self {
        let mut set = self.clone();
        set.shared_depth_enabled = false;
        set.shared_depth = None;
        set.preparation_id = Self::next_preparation_id();
        set.speaker_prepared.clear();
        set.prepared.clear();
        set
    }

    #[cfg(test)]
    pub(crate) fn diagnostic_front_ear_isolation(mut self, enabled: bool) -> Self {
        self.front_ear_isolation = enabled;
        self.preparation_id = Self::next_preparation_id();
        self.speaker_prepared.clear();
        self.prepared.clear();
        self
    }

    /// Measurement control only: same active profiles/routing/filter lengths,
    /// but remove residual excitation from the prepared speaker responses.
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    pub(crate) fn diagnostic_without_spatial_residual(&self) -> Self {
        let mut set = self.clone();
        set.spatial_cue_gain = 0.0;
        set.preparation_id = Self::next_preparation_id();
        set.speaker_prepared.clear();
        set.prepared.clear();
        set
    }
    #[cfg(any(test, feature = "pcm-diagnostic"))]
    pub(crate) fn diagnostic_linear_triangle_search(&self) -> Self {
        let mut set = self.clone();
        set.directional_grid = set.directional_grid.with_linear_triangle_control();
        set.preparation_id = Self::next_preparation_id();
        set.speaker_prepared.clear();
        set.prepared.clear();
        set
    }

    pub(crate) fn attenuate_moving_spatial_cues(&self) -> bool {
        self.spatial_cue_motion == SpatialCueMotion::Attenuated
    }

    pub(crate) fn effective_wet(&self, requested: f32) -> f32 {
        if self.spatial_cues_active() {
            0.04
        } else {
            requested
        }
    }

    fn room_alignment_active(&self, layout: &str) -> bool {
        self.cinema.enabled
            && self
                .room_profile
                .as_ref()
                .is_some_and(|profile| profile.layout == layout)
    }

    fn output_filter(
        &self,
        name: &str,
        layout: &str,
        pair: (Vec<f32>, Vec<f32>),
    ) -> (Vec<f32>, Vec<f32>) {
        if self.cinema.monitor.enabled {
            self.cinema.monitor.filter(name, pair)
        } else if self.room_alignment_active(layout) {
            self.cinema.monitor.alignment_filter(name, pair)
        } else {
            pair
        }
    }

    fn output_max_delay(&self) -> usize {
        if self.cinema.monitor.enabled {
            self.cinema.monitor.max_delay()
        } else if self.cinema.enabled && self.room_profile.is_some() {
            self.cinema.monitor.max_alignment_delay()
        } else {
            0
        }
    }

    pub(crate) fn reserve_speaker_taps(&mut self, taps: usize) {
        self.speaker_tap_floor = self.speaker_tap_floor.max(taps);
    }
    pub fn speaker_filter_len(&self) -> usize {
        if self.mobile_direct_only && !self.spatial_cues_active {
            return self
                .cache
                .iter()
                .map(|ir| ir.dry.len() / 2)
                .max()
                .unwrap_or(256)
                + crate::directional::INTERPOLATION_TAIL;
        }
        let shared_depth_taps = self.shared_depth.as_ref().map_or(0, |bank| {
            bank.max_taps()
                .saturating_add(self.shared_depth_delay_samples())
        });
        let base = self
            .cache
            .iter()
            .map(|ir| ir.wet.len() / 2)
            .max()
            .unwrap_or(8192)
            .max(
                self.speaker_set
                    .as_ref()
                    .map_or(0, |set| set.speaker_filter_len()),
            );
        let monitor_delay = self.output_max_delay();
        if !self.cinema.enabled {
            return (base + monitor_delay)
                .max(shared_depth_taps)
                .max(self.speaker_tap_floor);
        }
        let room = self.room_profile.as_ref().map_or(0, |p| {
            p.speakers
                .iter()
                .map(|s| s.room_left.len())
                .max()
                .unwrap_or(0)
        });
        let delay = self
            .cinema
            .speakers
            .values()
            .map(|s| (s.delay_ms * 48.0).round() as usize)
            .max()
            .unwrap_or(0);
        let tail = if self
            .cinema
            .speakers
            .values()
            .any(|s| s.low_db != 0.0 || s.high_db != 0.0)
        {
            2048
        } else {
            0
        };
        let preserve_direct = self
            .subject_id
            .as_deref()
            .is_some_and(|id| id.starts_with("personal-"))
            || self.room_profile.as_ref().is_some_and(|p| {
                p.measurement == "simulated"
                    && p.simulation
                        .as_ref()
                        .and_then(|v| v.get("sourceModel"))
                        .and_then(|v| v.as_str())
                        == Some("ideal-omnidirectional")
                    || crate::reference_room::is_profile(p)
            });
        let length = if preserve_direct {
            base + room
        } else {
            base.max(room)
        };
        (length + delay + tail + monitor_delay).max(self.speaker_tap_floor)
    }

    fn shared_depth_delay_samples(&self) -> usize {
        if self.diffuse_field_enabled && self.diffuse_field_filter.is_some() {
            crate::diffuse_field::COMMON_DELAY
        } else {
            0
        }
    }

    pub fn mixed_speaker(
        &self,
        name: &str,
        layout: &str,
        azimuth: f64,
        elevation: f64,
        wet: f32,
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        if self.mobile_direct_only && !self.spatial_cues_active {
            // Bed channels share the delay-aligned direct grid used by objects.
            // Do not fall back to a room-calibrated speaker or BRIR response.
            let (mut left, mut right) =
                self.directional_grid
                    .interpolate(&self.cache, azimuth, elevation);
            left.resize(self.speaker_filter_len(), 0.0);
            right.resize(self.speaker_filter_len(), 0.0);
            if self.front_ear_isolation {
                crate::front_ear::apply(&mut left, &mut right, azimuth, elevation, 1.0);
            }
            return Ok((left, right));
        }
        let profile = self
            .room_profile
            .as_ref()
            .filter(|profile| self.cinema.enabled && profile.layout == layout);
        let pair = if let Some(profile) = profile {
            let speaker = profile
                .speakers
                .iter()
                .find(|s| s.name == name)
                .ok_or("room profile missing speaker")?;
            // Ideal-source simulations supply room acoustics, not a replacement
            // listener. Their independent HRIR/distance reference must not change
            // the selected HRTF's front/rear direct-sound balance.
            let simulated_room = profile.measurement == "simulated"
                && profile
                    .simulation
                    .as_ref()
                    .and_then(|v| v.get("sourceModel"))
                    .and_then(|v| v.as_str())
                    == Some("ideal-omnidirectional")
                || crate::reference_room::is_profile(profile);
            if self.spatial_cues_active
                || simulated_room
                || self
                    .subject_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("personal-"))
            {
                let ir = if self.spatial_cues_active && self.historical_interpolation {
                    // Preserve the approved calibrated speaker anchors, including
                    // the standard-set fallback. Add only the cue residual below.
                    self.speaker_ir(azimuth, elevation)?
                } else if self.spatial_cues_active {
                    // Bundled profiles contain a snapshot of their original
                    // direct response. Keep only their residual: bed channels
                    // must use the same current interpolator as direct objects,
                    // including later notch-guard fixes.
                    let (left, right) =
                        self.directional_grid
                            .interpolate(&self.cache, azimuth, elevation);
                    let mut dry = left;
                    dry.extend_from_slice(&right);
                    StereoIr {
                        azimuth,
                        elevation,
                        dry,
                        wet: vec![],
                    }
                } else if simulated_room {
                    self.speaker_ir(azimuth, elevation)?
                } else {
                    self.nearest(azimuth, elevation)?
                };
                let n = ir.dry.len() / 2;
                let dry = (&ir.dry[..n], &ir.dry[n..]);
                // Keep the accepted personal direct response. The room contributes only
                // its measured residual; align the shared arrival reference, never each ear.
                let peak = |v: &[f32]| {
                    v.iter()
                        .enumerate()
                        .fold((0, 0.0_f32), |best, (i, x)| {
                            if x.abs() > best.1 { (i, x.abs()) } else { best }
                        })
                        .0
                };
                let onset = peak(dry.0).min(peak(dry.1));
                let shift = onset as isize - speaker.onset_sample as isize;
                // One scalar for both ears retains the simulated reflection ILD
                // and its direct-to-reverberant ratio; never normalize ears alone.
                let energy = |a: &[f32], b: &[f32]| {
                    a.iter().chain(b).map(|v| (*v as f64).powi(2)).sum::<f64>()
                };
                let residual_gain = if simulated_room || self.spatial_cues_active {
                    let reference = energy(&speaker.direct_left, &speaker.direct_right);
                    if reference <= 1e-20 {
                        return Err("simulated room has no direct reference".into());
                    }
                    (energy(dry.0, dry.1) / reference).sqrt() as f32
                } else {
                    1.0
                };
                let length = n.max(speaker.room_left.len().saturating_add_signed(shift));
                let mut left = vec![0.0; length];
                let mut right = vec![0.0; length];
                left[..n].copy_from_slice(dry.0);
                right[..n].copy_from_slice(dry.1);
                for (out, room, original) in [
                    (&mut left, &speaker.room_left, &speaker.direct_left),
                    (&mut right, &speaker.room_right, &speaker.direct_right),
                ] {
                    for (i, (r, d)) in room.iter().zip(original).enumerate() {
                        let target = i as isize + shift;
                        if target >= 0 && (target as usize) < length {
                            // One common scalar affects the separate spatial residual only.
                            // Direct HRIR, interaural ratio and arrival timing are unchanged.
                            let cue_gain = if self.spatial_cues_active {
                                self.spatial_cue_gain
                            } else {
                                1.0
                            };
                            out[target as usize] += (r - d) * residual_gain * cue_gain;
                        }
                    }
                }
                self.cinema.mix(
                    dry,
                    (&left, &right),
                    if wet == 0.0 { 0.0 } else { 1.0 },
                    onset,
                )
            } else if let Some(filter) = if self.diffuse_field_enabled {
                if self.active_diffuse_field_selection() == DiffuseFieldSelection::PerSource {
                    self.directional_grid
                        .local_diffuse_field_filter(azimuth, elevation)
                } else {
                    self.diffuse_field_filter.as_deref().cloned()
                }
            } else {
                None
            } {
                let (direct, room) = filter.apply_with_residual(
                    &speaker.direct_left,
                    &speaker.direct_right,
                    &speaker.room_left,
                    &speaker.room_right,
                );
                self.cinema.mix(
                    (&direct.0, &direct.1),
                    (&room.0, &room.1),
                    if wet == 0.0 { 0.0 } else { 1.0 },
                    speaker.onset_sample + crate::diffuse_field::COMMON_DELAY,
                )
            } else {
                self.cinema.mix(
                    (&speaker.direct_left, &speaker.direct_right),
                    (&speaker.room_left, &speaker.room_right),
                    if wet == 0.0 { 0.0 } else { 1.0 },
                    speaker.onset_sample,
                )
            }
        } else {
            let ir = self.speaker_ir(azimuth, elevation)?;
            let d = ir.dry.len() / 2;
            let r = ir.wet.len() / 2;
            let onset = 128
                + if self.diffuse_field_enabled && self.diffuse_field_filter.is_some() {
                    crate::diffuse_field::COMMON_DELAY
                } else {
                    0
                };
            self.cinema.mix(
                (&ir.dry[..d], &ir.dry[d..]),
                (&ir.wet[..r], &ir.wet[r..]),
                wet,
                onset,
            )
        };
        let (mut left, mut right) =
            self.output_filter(name, layout, self.cinema.calibrate(name, pair)?);
        left.resize(self.speaker_filter_len(), 0.0);
        right.resize(self.speaker_filter_len(), 0.0);
        if self.front_ear_isolation {
            // Apply after room/cue composition so the residual cannot restore
            // the muted branch. Bed and reflection buses share this preparation.
            crate::front_ear::apply(&mut left, &mut right, azimuth, elevation, 1.0);
        }
        if wet != 0.0 {
            // The zero-gain sentinel is available only through the host
            // diagnostic constructor; public gain controls reject zero. It
            // must also suppress the integrated shared bank while retaining
            // that bank's shape, active route and preparation contract.
            #[cfg(any(test, feature = "pcm-diagnostic"))]
            if self.spatial_cue_gain == 0.0 {
                return Ok((left, right));
            }
            if let Some(bank) = &self.shared_depth {
                bank.add_with_delay(
                    name,
                    layout,
                    &mut left,
                    &mut right,
                    self.shared_depth_delay_samples(),
                )?;
            }
        }
        Ok((left, right))
    }

    pub fn prepared_speaker(
        &mut self,
        name: &str,
        layout: &str,
        azimuth: f64,
        elevation: f64,
        wet: f32,
    ) -> Result<crate::convolution::PreparedStereoFilter, String> {
        let key = (name.to_string(), layout.to_string(), wet.to_bits());
        if let Some(filter) = self.speaker_prepared.get(&key) {
            return Ok((**filter).clone());
        }
        let (left, right) = self.mixed_speaker(name, layout, azimuth, elevation, wet)?;
        let convolver = crate::convolution::StereoPartitionedConvolver::new(
            &left,
            &right,
            crate::convolution::DEFAULT_PARTITION,
        )?;
        let filter = convolver.prepared_filter();
        self.speaker_prepared
            .insert(key, std::sync::Arc::new(filter.clone()));
        Ok(filter)
    }

    pub fn prepared_focus_speaker(
        &mut self,
        name: &str,
        layout: &str,
        azimuth: f64,
        elevation: f64,
        wet: f32,
        background: bool,
    ) -> Result<std::sync::Arc<crate::convolution::PreparedStereoFilter>, String> {
        let key = (
            format!("focus:{background}:{name}"),
            layout.to_string(),
            wet.to_bits(),
        );
        if let Some(filter) = self.speaker_prepared.get(&key) {
            return Ok(filter.clone());
        }
        let (mut left, mut right) = self.mixed_speaker(name, layout, azimuth, elevation, wet)?;
        // The 1.5 kHz one-pole tail falls below 2e-11 within 128 samples.
        // Reserve the same partition for both paths so focus can crossfade.
        for ear in [&mut left, &mut right] {
            ear.resize(
                self.speaker_filter_len() + crate::convolution::DEFAULT_PARTITION,
                0.0,
            );
            if background {
                let mut filter = crate::focus::BackgroundFilter::default();
                for tap in ear {
                    *tap = filter.process(*tap);
                }
            }
        }
        let filter = crate::convolution::StereoPartitionedConvolver::new(
            &left,
            &right,
            crate::convolution::DEFAULT_PARTITION,
        )?
        .prepared_filter();
        let filter = std::sync::Arc::new(filter);
        self.speaker_prepared.insert(key, filter.clone());
        Ok(filter)
    }

    pub fn prepared_reflection_speaker(
        &mut self,
        name: &str,
        layout: &str,
        azimuth: f64,
        elevation: f64,
        wet: f32,
        background: bool,
    ) -> Result<std::sync::Arc<crate::convolution::PreparedStereoFilter>, String> {
        let key = (
            format!("residual:{background}:{name}"),
            layout.to_string(),
            wet.to_bits(),
        );
        if let Some(filter) = self.speaker_prepared.get(&key) {
            return Ok(filter.clone());
        }
        let mut filter = (*self
            .prepared_focus_speaker(name, layout, azimuth, elevation, wet, background)?)
        .clone();
        let dry = self.prepared_focus_speaker(name, layout, azimuth, elevation, 0.0, background)?;
        filter.add_scaled(&dry, -1.0);
        let filter = std::sync::Arc::new(filter);
        self.speaker_prepared.insert(key, filter.clone());
        Ok(filter)
    }

    pub fn nearest_direction(&self, azimuth: f64, elevation: f64) -> Result<(f64, f64), String> {
        Ok(*self
            .nearest_directions(azimuth, elevation, 1)?
            .first()
            .expect("non-empty direction result"))
    }

    /// Returns the closest distinct measured directions in descending angular
    /// proximity. Native object spread uses these local HRTF taps rather than
    /// smearing energy across the entire measurement set.
    pub fn nearest_directions(
        &self,
        azimuth: f64,
        elevation: f64,
        count: usize,
    ) -> Result<Vec<(f64, f64)>, String> {
        if count == 0 || self.positions.is_empty() {
            return Err("HRTF set is empty".into());
        }
        let target = unit(azimuth, elevation);
        let mut directions: Vec<_> = self
            .positions
            .iter()
            .map(|position| {
                (
                    dot(unit(position.azimuth, position.elevation), target),
                    (position.azimuth, position.elevation),
                )
            })
            .collect();
        directions.sort_by(|left, right| right.0.total_cmp(&left.0));
        Ok(directions
            .into_iter()
            .take(count.min(self.positions.len()))
            .map(|(_, direction)| direction)
            .collect())
    }

    /// Builds the calibrated runtime filter `dry + wet_weight * (wet - dry)`.
    /// No room filtering or energy normalization is repeated at runtime.
    pub fn mixed_nearest(
        &self,
        azimuth: f64,
        elevation: f64,
        wet_weight: f32,
    ) -> Result<(f64, f64, Vec<f32>, Vec<f32>), String> {
        let ir = self.nearest(azimuth, elevation)?;
        if ir.dry.len() % 2 != 0 || ir.wet.len() % 2 != 0 {
            return Err("packed stereo HRTF length is invalid".into());
        }
        let dry_len = ir.dry.len() / 2;
        if self.mobile_direct_only {
            return Ok((
                ir.azimuth,
                ir.elevation,
                ir.dry[..dry_len].to_vec(),
                ir.dry[dry_len..].to_vec(),
            ));
        }
        let wet_len = ir.wet.len() / 2;
        if wet_len < dry_len {
            return Err("wet HRTF is shorter than dry HRTF".into());
        }
        let weight = wet_weight.clamp(0.0, 1.0);
        let mut left = vec![0.0; wet_len];
        let mut right = vec![0.0; wet_len];
        for index in 0..wet_len {
            let dry_left = if index < dry_len { ir.dry[index] } else { 0.0 };
            let dry_right = if index < dry_len {
                ir.dry[index + dry_len]
            } else {
                0.0
            };
            left[index] = dry_left + weight * (ir.wet[index] - dry_left);
            right[index] = dry_right + weight * (ir.wet[index + wet_len] - dry_right);
        }
        Ok((ir.azimuth, ir.elevation, left, right))
    }

    pub fn mixed_direction(
        &self,
        measured_azimuth: f64,
        measured_elevation: f64,
        wet_weight: f32,
    ) -> Result<(Vec<f32>, Vec<f32>), String> {
        let position = self
            .positions
            .iter()
            .find(|position| {
                position.azimuth == measured_azimuth && position.elevation == measured_elevation
            })
            .ok_or("measured HRTF direction is not in this set")?;
        let index = self
            .positions
            .iter()
            .position(|entry| std::ptr::eq(entry, position))
            .expect("position iterator and find refer to the same set");
        let ir = self
            .cache
            .get(index)
            .ok_or("HRTF cache is missing a manifest position")?;
        if ir.dry.len() % 2 != 0 || ir.wet.len() % 2 != 0 {
            return Err("packed stereo HRTF length is invalid".into());
        }
        let dry_len = ir.dry.len() / 2;
        if self.mobile_direct_only {
            return Ok((ir.dry[..dry_len].to_vec(), ir.dry[dry_len..].to_vec()));
        }
        let wet_len = ir.wet.len() / 2;
        if wet_len < dry_len {
            return Err("wet HRTF is shorter than dry HRTF".into());
        }
        let weight = wet_weight.clamp(0.0, 1.0);
        let mut left = vec![0.0; wet_len];
        let mut right = vec![0.0; wet_len];
        for sample in 0..wet_len {
            let dry_left = if sample < dry_len {
                ir.dry[sample]
            } else {
                0.0
            };
            let dry_right = if sample < dry_len {
                ir.dry[sample + dry_len]
            } else {
                0.0
            };
            left[sample] = dry_left + weight * (ir.wet[sample] - dry_left);
            right[sample] = dry_right + weight * (ir.wet[sample + wet_len] - dry_right);
        }
        Ok((left, right))
    }

    /// Returns a prepared FFT filter for an exact measured direction, caching
    /// the partition spectra so direction changes do not allocate or re-plan.
    pub fn prepared_direction(
        &mut self,
        azimuth: f64,
        elevation: f64,
        wet_weight: f32,
    ) -> Result<crate::convolution::PreparedStereoFilter, String> {
        let (az, el) = Self::direction_key(azimuth, elevation);
        let key = (az, el, wet_weight.clamp(0.0, 1.0).to_bits());
        if let Some(filter) = self.prepared.get(&key) {
            return Ok(filter.clone());
        }
        let (left, right) = self.mixed_direction(azimuth, elevation, wet_weight)?;
        let convolver = crate::convolution::StereoPartitionedConvolver::new(
            &left,
            &right,
            crate::convolution::DEFAULT_PARTITION,
        )?;
        let filter = convolver.prepared_filter();
        self.prepared.insert(key, filter.clone());
        Ok(filter)
    }
}

static ATOMIC_WRITE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn temporary_sibling_path(path: &Path) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("cannot derive temporary path for {}", path.display()))?;
    let sequence = ATOMIC_WRITE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(
        ".{file_name}.{}.{}.tmp",
        std::process::id(),
        sequence
    )))
}

fn write_file_atomically(path: &Path, contents: &[u8]) -> Result<(), String> {
    write_file_atomically_with(path, contents, |_| Ok(()))
}

fn write_file_atomically_with(
    path: &Path,
    contents: &[u8],
    before_replace: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let temporary_path = temporary_sibling_path(path)?;
    let result = (|| {
        let mut temporary = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary_path)
            .map_err(|error| error.to_string())?;
        temporary
            .write_all(contents)
            .map_err(|error| error.to_string())?;
        #[cfg(unix)]
        if let Ok(metadata) = std::fs::metadata(path) {
            temporary
                .set_permissions(metadata.permissions())
                .map_err(|error| error.to_string())?;
        }
        temporary.sync_all().map_err(|error| error.to_string())?;
        drop(temporary);
        before_replace(&temporary_path)?;
        std::fs::rename(&temporary_path, path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary_path);
    }
    result
}

fn unit(azimuth: f64, elevation: f64) -> [f64; 3] {
    let az = azimuth.to_radians();
    let el = elevation.to_radians();
    [el.cos() * az.sin(), el.cos() * az.cos(), el.sin()]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn read_packed_f32(path: &Path) -> Result<Vec<f32>, String> {
    let bytes = read(path).map_err(|error| error.to_string())?;
    if bytes.len() == 0 || bytes.len() % 8 != 0 {
        return Err(format!("invalid packed stereo IR: {}", path.display()));
    }
    Ok(bytes
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect())
}

#[cfg(test)]
mod raw_tests {
    use super::*;

    fn manifest_with_diffuse_field(field: serde_json::Value) -> Manifest {
        serde_json::from_value(serde_json::json!({
            "sampleRate": 48_000,
            "processing": {
                "calibrated": true,
                "diffuseField": field
            },
            "positions": []
        }))
        .unwrap()
    }

    #[test]
    fn diffuse_field_provenance_rejects_contradictory_preparation_records() {
        let provenance = |state: &str, preparation: &str, method: serde_json::Value| {
            manifest_diffuse_field_provenance(&manifest_with_diffuse_field(serde_json::json!({
                "state": state,
                "preparation": preparation,
                "method": method,
                "perEar": true
            })))
        };

        assert_eq!(
            provenance(
                "publisher-equalized",
                "none",
                serde_json::json!("sadie-ii-two-stage-dfe")
            )
            .unwrap(),
            crate::diffuse_field::Provenance::PublisherEqualized
        );
        assert_eq!(
            provenance("unverified", "none", serde_json::Value::Null).unwrap(),
            crate::diffuse_field::Provenance::Unverified
        );
        assert_eq!(
            provenance("not-equalized", "none", serde_json::Value::Null).unwrap(),
            crate::diffuse_field::Provenance::NotEqualized
        );
        for preparation in ["sda-hdf-dtf-v1", "sda-hdf-dtf-v2"] {
            let parsed = serde_json::from_value::<DiffuseFieldPreparation>(
                serde_json::json!(preparation),
            )
            .unwrap();
            assert!(parsed.is_sda());
            assert_eq!(parsed.method(), Some(preparation));
        }
        for (state, expected) in [
            ("unverified", crate::diffuse_field::Provenance::Unverified),
            (
                "not-equalized",
                crate::diffuse_field::Provenance::NotEqualized,
            ),
        ] {
            assert_eq!(
                provenance(state, "sda-hdf-dtf-v1", serde_json::json!("sda-hdf-dtf-v1")).unwrap(),
                expected
            );
            assert_eq!(
                provenance(state, "sda-hdf-dtf-v2", serde_json::json!("sda-hdf-dtf-v2")).unwrap(),
                expected
            );
        }

        assert!(
            provenance(
                "publisher-equalized",
                "sda-hdf-dtf-v1",
                serde_json::json!("sda-hdf-dtf-v1")
            )
            .unwrap_err()
            .contains("cannot also request")
        );
        for state in ["unverified", "not-equalized"] {
            for method in [
                serde_json::Value::Null,
                serde_json::json!("sda-hdf-dtf-v0"),
                serde_json::json!("sadie-ii-two-stage-dfe"),
            ] {
                assert!(
                    provenance(state, "sda-hdf-dtf-v1", method)
                        .unwrap_err()
                        .contains("does not match its version")
                );
            }
            assert!(
                provenance(state, "none", serde_json::json!("sda-hdf-dtf-v1"))
                    .unwrap_err()
                    .contains("must not declare a preparation method")
            );
        }
    }

    #[test]
    fn precomputed_diffuse_field_filter_validates_source_and_coefficient_digests() {
        let taps = crate::diffuse_field::FILTER_TAPS;
        let filter =
            crate::diffuse_field::Filter::from_taps(vec![0.0; taps], vec![0.0; taps]).unwrap();
        let manifest = |preparation: &str, source_sha256: &str, filter_sha256: &str| {
            serde_json::from_value::<Manifest>(serde_json::json!({
                "sampleRate": 48_000,
                "processing": {
                    "calibrated": true,
                    "diffuseField": {
                        "state": "unverified",
                        "preparation": preparation,
                        "method": preparation,
                        "perEar": true
                    },
                    "diffuseFieldFilter": {
                        "schemaVersion": 1,
                        "method": preparation,
                        "sampleRate": 48_000,
                        "taps": taps,
                        "sourceSha256": source_sha256,
                        "filterSha256": filter_sha256,
                        "left": vec![0.0_f32; taps],
                        "right": vec![0.0_f32; taps]
                    }
                },
                "positions": []
            }))
            .unwrap()
        };
        let valid_hash = diffuse_field_filter_sha256(&filter, crate::diffuse_field::LEGACY_ALGORITHM);
        assert!(
            precomputed_diffuse_field_filter(
                &manifest("sda-hdf-dtf-v1", "wrong", &valid_hash),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap_err()
            .contains("sourceSha256")
        );
        assert!(
            precomputed_diffuse_field_filter(
                &manifest("sda-hdf-dtf-v1", "expected", "wrong"),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap_err()
            .contains("filterSha256")
        );
        assert!(
            precomputed_diffuse_field_filter(
                &manifest("none", "expected", &valid_hash),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap_err()
            .contains("requires a versioned SDA diffuseField preparation")
        );
        assert!(
            precomputed_diffuse_field_filter(
                &manifest("sda-hdf-dtf-v1", "expected", &valid_hash),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap()
            .is_some()
        );
        let v2_hash = diffuse_field_filter_sha256(&filter, crate::diffuse_field::ALGORITHM);
        assert!(
            precomputed_diffuse_field_filter(
                &manifest(crate::diffuse_field::ALGORITHM, "expected", &valid_hash),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap_err()
            .contains("filterSha256")
        );
        assert!(
            precomputed_diffuse_field_filter(
                &manifest(crate::diffuse_field::ALGORITHM, "expected", &v2_hash),
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap()
            .is_some()
        );
        let missing: Manifest = serde_json::from_value(serde_json::json!({
            "sampleRate": 48_000,
            "processing": {
                "calibrated": true,
                "diffuseField": {
                    "state": "unverified",
                    "preparation": "none",
                    "method": null,
                    "perEar": true
                }
            },
            "positions": []
        }))
        .unwrap();
        assert!(
            precomputed_diffuse_field_filter(
                &missing,
                crate::diffuse_field::Provenance::Unverified,
                "expected",
            )
            .unwrap_err()
            .contains("no precomputed diffuseFieldFilter")
        );
    }

    fn digest_hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn source_digest_normalizes_recipe_line_endings_and_pins_recipe() {
        assert_eq!(
            normalized_recipe_sha256(b"{\r\n  \"points\": []\r\n}\r\n"),
            normalized_recipe_sha256(b"{\n  \"points\": []\n}\n")
        );
        assert_eq!(
            digest_hex(&normalized_recipe_sha256(include_bytes!(
                "../assets/shared-clarity/recipe.json"
            ))),
            "2f1e82a43e5f1569814e169dbd798bc03d1c5abd136e3d2775bf0dc959252325"
        );
    }

    #[test]
    fn prepared_source_digest_changes_with_raw_samples_sample_rate_and_clarity() {
        let cache = vec![StereoIr {
            azimuth: 30.0,
            elevation: 10.0,
            dry: vec![0.25, -0.5, 0.125, 0.75],
            wet: vec![0.5, -0.25, 0.0625, -0.125],
        }];
        let clarity = prepared_hrtf_source_sha256(&cache, 48_000, true);
        let mut changed_samples = cache.clone();
        changed_samples[0].dry[0] =
            f32::from_bits(changed_samples[0].dry[0].to_bits() ^ 1);

        assert_ne!(
            clarity,
            prepared_hrtf_source_sha256(&changed_samples, 48_000, true)
        );
        assert_ne!(
            clarity,
            prepared_hrtf_source_sha256(&cache, 44_100, true)
        );
        assert_ne!(
            clarity,
            prepared_hrtf_source_sha256(&cache, 48_000, false)
        );
    }

    #[test]
    fn atomic_manifest_write_keeps_the_previous_file_on_failure() {
        let root = std::env::temp_dir().join(format!(
            "sda-atomic-hrtf-manifest-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hrtf-set.json");
        let original = b"{\"revision\":\"original\"}\n";
        let replacement = b"{\"revision\":\"replacement\"}\n";
        std::fs::write(&path, original).unwrap();

        let error = write_file_atomically_with(&path, replacement, |temporary_path| {
            assert_eq!(temporary_path.parent(), Some(root.as_path()));
            assert_eq!(std::fs::read(temporary_path).unwrap(), replacement);
            Err("injected failure before replace".into())
        })
        .unwrap_err();
        assert!(error.contains("injected failure"));
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let remaining: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(remaining, vec![std::ffi::OsString::from("hrtf-set.json")]);

        write_file_atomically(&path, replacement).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), replacement);
        let remaining: Vec<_> = std::fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(remaining, vec![std::ffi::OsString::from("hrtf-set.json")]);

        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn bundled_apple_asset_uses_precomputed_filter_without_design_metadata_mismatch() {
        for family in ["hrtf", "hrtf-dense"] {
            let expected_source_sha256 = match family {
                "hrtf" => "11b986357d3561a2a93a399ef6204efda36d7988a8ae6c2b970d604324e0de30",
                "hrtf-dense" => {
                    "b1c14a3d00be1e9225b20ae61614374e511df4303324b195a7e43ebd722ba4ed"
                }
                _ => unreachable!(),
            };
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../assets/hrtf/apple-hrtfhq-v1/{family}/hrtf-set.json"
            ));
            let manifest: Manifest = serde_json::from_slice(&read(&path).unwrap()).unwrap();
            let field = manifest.processing.diffuse_field.as_ref().unwrap();
            assert_eq!(field.preparation, DiffuseFieldPreparation::SdaHdfDtfV2);
            assert_eq!(field.state, DiffuseFieldState::Unverified);
            let precomputed = manifest.processing.diffuse_field_filter.as_ref().unwrap();
            assert_eq!(precomputed.taps, crate::diffuse_field::FILTER_TAPS);
            assert_eq!(precomputed.left.len(), crate::diffuse_field::FILTER_TAPS);
            assert_eq!(precomputed.right.len(), crate::diffuse_field::FILTER_TAPS);
            assert_eq!(precomputed.source_sha256, expected_source_sha256);

            let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
            assert_eq!(
                set.diffuse_field_source_sha256.as_deref(),
                Some(expected_source_sha256)
            );
            assert!(set.diffuse_field_filter().is_some(), "{family}");
            assert!(set.set_diffuse_field_enabled(true).unwrap(), "{family}");
            assert!(set.diffuse_field_enabled(), "{family}");
        }
    }

    #[test]
    fn apple_hrtfhq_global_and_local_diffuse_field_corrections_stay_bounded() {
        let response_db = |taps: &[f32], frequency: f64| {
            let (mut real, mut imaginary) = (0.0_f64, 0.0_f64);
            for (index, tap) in taps.iter().enumerate() {
                let phase = -std::f64::consts::TAU * frequency * index as f64 / 48_000.0;
                real += f64::from(*tap) * phase.cos();
                imaginary += f64::from(*tap) * phase.sin();
            }
            20.0 * real.hypot(imaginary).log10()
        };

        for family in ["hrtf", "hrtf-dense"] {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "../../assets/hrtf/apple-hrtfhq-v1/{family}/hrtf-set.json"
            ));
            let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
            let global = set.diffuse_field_filter().unwrap();
            let (left, right) = global.taps_pair();
            for taps in [left, right] {
                let anchor = response_db(taps, 1_000.0);
                for frequency in [125.0, 250.0, 500.0, 2_000.0, 4_000.0, 8_000.0, 12_000.0, 14_000.0] {
                    let correction = response_db(taps, frequency) - anchor;
                    assert!(
                        correction.abs() <= 3.35,
                        "{family} v2 correction {correction:.2} dB at {frequency} Hz exceeds its +/-3 dB target"
                    );
                }
            }

            if family != "hrtf-dense" {
                continue;
            }
            assert!(set.set_diffuse_field_mode(true, true).unwrap());
            let model = set.local_diffuse_field_model.as_ref().unwrap();
            assert!(model.max_residual_db().iter().all(|db| *db <= 1.5 + 1.0e-9));
            assert!(model.max_interaural_residual_db() <= 1.5 + 1.0e-9);
            // Low confidence and the cue guard blend the local target back
            // toward the global response; the blended FIR uses its wider envelope.
            for (direction, filter) in model.filters().iter().enumerate() {
                let (left, right) = filter.taps_pair();
                for taps in [left, right] {
                    let anchor = response_db(taps, 1_000.0);
                    for frequency in [500.0, 2_000.0, 8_000.0, 12_000.0] {
                        let correction = response_db(taps, frequency) - anchor;
                        assert!(
                            correction.abs() <= 3.35,
                            "{family} local direction {direction} blended correction {correction:.2} dB at {frequency} Hz exceeds the global envelope plus FIR tolerance"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_manifest_loads_raw_and_rejects_enable() {
        let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json");
        let original: serde_json::Value = serde_json::from_slice(&read(&source).unwrap()).unwrap();
        let expected = NativeHrtfSet::load_calibrated(&source).unwrap();
        let root = std::env::temp_dir().join(format!(
            "sda-legacy-dfe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hrtf-set.json");

        let mut legacy = original.clone();
        for position in legacy["positions"].as_array_mut().unwrap() {
            for key in ["dry", "wet"] {
                position[key] = serde_json::json!(
                    source
                        .parent()
                        .unwrap()
                        .join(position[key].as_str().unwrap())
                );
            }
        }
        legacy["processing"]
            .as_object_mut()
            .unwrap()
            .remove("diffuseField");
        legacy["processing"]
            .as_object_mut()
            .unwrap()
            .remove("diffuseFieldFilter");
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let mut raw = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert!(raw.diffuse_field_filter().is_none());
        assert_eq!(raw.cache.len(), expected.raw_cache.len());
        assert_eq!(raw.cache[0].dry, expected.raw_cache[0].dry);
        assert!(
            raw.set_diffuse_field_enabled(true)
                .unwrap_err()
                .contains("no precomputed diffuseFieldFilter")
        );
        assert!(!raw.diffuse_field_enabled());

        let mut missing = legacy.clone();
        missing["processing"]["diffuseField"] = original["processing"]["diffuseField"].clone();
        std::fs::write(&path, serde_json::to_vec(&missing).unwrap()).unwrap();
        let missing_error = NativeHrtfSet::load_calibrated(&path).unwrap_err();
        assert!(
            missing_error.contains("diffuseFieldFilter is missing"),
            "{missing_error}"
        );

        let mut corrupt = legacy;
        corrupt["processing"]["diffuseField"] = original["processing"]["diffuseField"].clone();
        corrupt["processing"]["diffuseFieldFilter"] =
            original["processing"]["diffuseFieldFilter"].clone();
        corrupt["processing"]["diffuseFieldFilter"]["filterSha256"] = serde_json::json!("00");
        std::fs::write(&path, serde_json::to_vec(&corrupt).unwrap()).unwrap();
        assert!(
            NativeHrtfSet::load_calibrated(&path)
                .unwrap_err()
                .contains("filterSha256")
        );

        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    #[ignore = "release startup-latency probe; run with --release --ignored --nocapture"]
    fn probe_precomputed_hrtf_load_latency() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let apple = root.join("assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
        let sadie = root.join("apps/web/public/hrtf/hrtf-set.json");
        let raw_apple = NativeHrtfSet::load_without_shared_clarity(&apple).unwrap();

        let apple_started = std::time::Instant::now();
        let apple_set = NativeHrtfSet::load_calibrated(&apple).unwrap();
        let apple_total = apple_started.elapsed();
        let apple_filter = apple_set.diffuse_field_filter().unwrap().clone();
        let apple_hash_started = std::time::Instant::now();
        let apple_hash = prepared_hrtf_source_sha256(
            raw_apple.raw_cache.as_slice(),
            raw_apple.sample_rate,
            true,
        );
        let apple_hash_elapsed = apple_hash_started.elapsed();
        assert_eq!(
            apple_set.diffuse_field_source_sha256.as_deref(),
            Some(apple_hash.as_str())
        );
        let mut apple_equalized = (*apple_set.raw_cache).clone();
        let apple_apply_started = std::time::Instant::now();
        crate::diffuse_field::apply_precomputed_filter(
            &mut apple_equalized,
            48_000,
            crate::diffuse_field::Provenance::Unverified,
            &apple_filter,
        )
        .unwrap();
        let apple_apply = apple_apply_started.elapsed();
        let apple_grid_started = std::time::Instant::now();
        let _apple_grid = crate::directional::Grid::new(&apple_equalized);
        let apple_grid = apple_grid_started.elapsed();

        let sadie_started = std::time::Instant::now();
        let sadie_set = NativeHrtfSet::load_calibrated(&sadie).unwrap();
        let sadie_total = sadie_started.elapsed();
        let sadie_grid_started = std::time::Instant::now();
        let _sadie_grid = crate::directional::Grid::new(sadie_set.raw_cache.as_slice());
        let sadie_grid = sadie_grid_started.elapsed();

        println!(
            "{{\"apple\":{{\"directions\":{},\"totalMs\":{:.3},\"hashMs\":{:.3},\"applyFirMs\":{:.3},\"gridMs\":{:.3}}},\"sadie\":{{\"directions\":{},\"totalMs\":{:.3},\"gridMs\":{:.3}}}}}",
            apple_set.positions.len(),
            apple_total.as_secs_f64() * 1000.0,
            apple_hash_elapsed.as_secs_f64() * 1000.0,
            apple_apply.as_secs_f64() * 1000.0,
            apple_grid.as_secs_f64() * 1000.0,
            sadie_set.positions.len(),
            sadie_total.as_secs_f64() * 1000.0,
            sadie_grid.as_secs_f64() * 1000.0,
        );
    }

    #[test]
    fn prepared_diffuse_field_bank_switches_atomically_and_reverts_bit_exact() {
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let raw = set.nearest(0.0, 0.0).unwrap().dry;
        assert!(!set.diffuse_field_enabled());
        assert_eq!(
            set.diffuse_field_provenance(),
            crate::diffuse_field::Provenance::NotEqualized
        );
        assert!(set.diffuse_field_filter().is_some());
        assert!(set.set_diffuse_field_enabled(true).unwrap());
        assert!(set.diffuse_field_enabled());
        let equalized = set.nearest(0.0, 0.0).unwrap().dry;
        assert_ne!(equalized.len(), raw.len());
        assert!(set.set_diffuse_field_enabled(false).unwrap());
        assert_eq!(set.nearest(0.0, 0.0).unwrap().dry, raw);
    }

    #[test]
    fn per_source_diffuse_field_switches_three_ways_and_gives_bed_directions_distinct_filters() {
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let raw = set.nearest(0.0, 0.0).unwrap().dry;
        let first = set.positions[0].azimuth;
        let first_elevation = set.positions[0].elevation;
        let second = set.positions[1].azimuth;
        let second_elevation = set.positions[1].elevation;

        assert!(set.set_diffuse_field_mode(true, false).unwrap());
        let global = set.nearest(0.0, 0.0).unwrap().dry;
        assert!(set.set_diffuse_field_mode(true, true).unwrap());
        assert!(set.diffuse_field_enabled());
        assert!(set.per_source_diffuse_field_enabled());
        let local = set.nearest(0.0, 0.0).unwrap().dry;
        assert_ne!(local, global);
        assert_ne!(local, raw);

        let first_filter = set
            .mixed_speaker("FrontLeft", "7.1.4", first, first_elevation, 0.0)
            .unwrap();
        let second_filter = set
            .mixed_speaker("FrontRight", "7.1.4", second, second_elevation, 0.0)
            .unwrap();
        assert_ne!(first_filter, second_filter);

        assert!(set.set_diffuse_field_mode(false, true).unwrap());
        assert!(!set.diffuse_field_enabled());
        assert!(!set.per_source_diffuse_field_enabled());
        assert_eq!(set.nearest(0.0, 0.0).unwrap().dry, raw);
    }

    #[test]
    fn diffuse_reference_cache_is_partitioned_by_selected_bank() {
        let set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let direction = crate::directional::Direction {
            perceptual_width: false,
            position: [0.3, 0.8, 0.5],
            head: None,
            width: 0.0,
            height: 0.0,
            depth: 0.0,
            diffuse: 0.35,
            horizontal_only: false,
        };
        let layout = crate::vbap::LayoutId::Dolby7_1_4;
        let raw = set.diffuse_reference(direction, layout).unwrap();

        // A cloned preparation candidate shares the cache container. Enabling
        // and querying the candidate before its renderer is published must not
        // replace the raw bank's cached reference energy.
        let mut candidate = set.clone();
        assert!(candidate.set_diffuse_field_enabled(true).unwrap());
        let equalized = candidate.diffuse_reference(direction, layout).unwrap();
        assert_ne!(raw, equalized);
        assert_eq!(set.diffuse_reference(direction, layout).unwrap(), raw);

        let raw_key = (
            std::sync::Arc::as_ptr(&set.raw_cache) as usize,
            layout.as_str(),
            false,
        );
        let equalized_key = (
            std::sync::Arc::as_ptr(set.diffuse_field_cache.as_ref().unwrap()) as usize,
            layout.as_str(),
            false,
        );
        {
            let references = candidate.diffuse_references.lock().unwrap();
            assert_eq!(references.len(), 2);
            assert!(references.contains_key(&raw_key));
            assert!(references.contains_key(&equalized_key));
        }

        // Switching back and forth reuses both bounded entries. A rejected
        // candidate leaves the still-selected raw bank unchanged.
        assert!(candidate.set_diffuse_field_enabled(false).unwrap());
        assert_eq!(
            candidate.diffuse_reference(direction, layout).unwrap(),
            raw
        );
        let mut rejected = set.clone();
        rejected.remove_diffuse_field_bank_for_test();
        assert!(rejected.set_diffuse_field_enabled(true).is_err());
        assert_eq!(set.diffuse_reference(direction, layout).unwrap(), raw);
        assert_eq!(candidate.diffuse_references.lock().unwrap().len(), 2);
    }

    #[test]
    fn missing_diffuse_field_bank_rejects_enable_without_mutating_selection() {
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        set.remove_diffuse_field_bank_for_test();
        assert!(!set.diffuse_field_enabled());
        assert!(
            set.set_diffuse_field_enabled(true)
                .unwrap_err()
                .contains("no precomputed diffuseFieldFilter")
        );
        assert!(!set.diffuse_field_enabled());
    }

    #[test]
    fn missing_companion_bank_rejects_enable_before_primary_changes() {
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        let mut companion = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        companion.remove_diffuse_field_bank_for_test();
        set.speaker_set = Some(Box::new(companion));
        let raw = set.nearest(0.0, 0.0).unwrap().dry;
        let preparation_id = set.preparation_id();

        assert!(
            set.set_diffuse_field_enabled(true)
                .unwrap_err()
                .contains("no precomputed diffuseFieldFilter")
        );
        assert!(!set.diffuse_field_enabled());
        assert_eq!(set.preparation_id(), preparation_id);
        assert_eq!(set.nearest(0.0, 0.0).unwrap().dry, raw);
        assert!(!set.speaker_set.as_ref().unwrap().diffuse_field_enabled());
    }

    #[test]
    fn dense_and_companion_share_reference_across_boundary_switching() {
        let root = std::env::temp_dir().join(format!(
            "sda-dense-dfe-reference-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let write_bank = |directory: &str, directions: usize, scale: f32, front: bool| {
            let path = root.join(directory);
            std::fs::create_dir_all(&path).unwrap();
            let taps = 128;
            let mut left = vec![0.0_f32; taps];
            let mut right = vec![0.0_f32; taps];
            for index in 0..taps - 24 {
                left[index + 8] = (0.92_f32.powi(index as i32)
                    * (index as f32 * 0.31).sin())
                    * scale;
                right[index + 12] = (0.88_f32.powi(index as i32)
                    * (index as f32 * 0.23 + 0.4).cos())
                    * 0.8
                    * scale;
            }
            let mut packed = left;
            packed.extend_from_slice(&right);
            let bytes: Vec<u8> = packed
                .iter()
                .flat_map(|sample| sample.to_le_bytes())
                .collect();
            std::fs::write(path.join("ir.f32"), bytes).unwrap();

            let golden = std::f64::consts::PI * (3.0 - 5.0_f64.sqrt());
            let mut positions = Vec::with_capacity(directions);
            if front {
                positions.push(serde_json::json!({
                    "azimuth": 0.0,
                    "elevation": 0.0,
                    "dry": "ir.f32",
                    "wet": "ir.f32"
                }));
            }
            for index in 0..directions - usize::from(front) {
                let z = 1.0 - 2.0 * (index as f64 + 0.5) / (directions - usize::from(front)) as f64;
                let radius = (1.0 - z * z).max(0.0).sqrt();
                let angle = golden * index as f64;
                let azimuth = (-(radius * angle.cos())).atan2(radius * angle.sin()).to_degrees();
                let elevation = z.asin().to_degrees();
                positions.push(serde_json::json!({
                    "azimuth": azimuth,
                    "elevation": elevation,
                    "dry": "ir.f32",
                    "wet": "ir.f32"
                }));
            }
            let manifest = serde_json::json!({
                "schemaVersion": 2,
                "sampleRate": 48000,
                "calibrationVersion": 4,
                "completeSubject": true,
                "subjectId": "dfe-reference-test",
                "processing": {
                    "calibrated": true,
                    "preserveMeasurements": true,
                    "diffuseField": {
                        "state": "unverified",
                        "preparation": "sda-hdf-dtf-v1",
                        "method": "sda-hdf-dtf-v1",
                        "perEar": true
                    }
                },
                "positions": positions
            });
            std::fs::write(path.join("hrtf-set.json"), manifest.to_string()).unwrap();
        };
        write_bank("hrtf-dense", 61, 1.0, false);
        write_bank("hrtf", 17, 0.7, true);

        let mut set = NativeHrtfSet::load_calibrated_policy(
            &root.join("hrtf-dense/hrtf-set.json"),
            true,
            true,
            true,
            None,
        )
        .unwrap();
        let primary_reference = crate::diffuse_field::filter_reference_1khz(
            set.raw_cache.as_slice(),
            set.sample_rate,
            set.diffuse_field_filter().unwrap().as_ref(),
        )
        .unwrap();
        let companion = set.speaker_set.as_ref().unwrap();
        let companion_reference = crate::diffuse_field::filter_reference_1khz(
            companion.raw_cache.as_slice(),
            companion.sample_rate,
            companion.diffuse_field_filter().unwrap().as_ref(),
        )
        .unwrap();
        for ear in 0..2 {
            assert!(
                (primary_reference[ear] - companion_reference[ear]).abs()
                    / primary_reference[ear]
                    < 1.0e-5
            );
        }

        let primary_hdf =
            crate::diffuse_field::measure_hdf_db(set.diffuse_field_cache.as_ref().unwrap(), 48_000)
                .unwrap();
        let companion_hdf = crate::diffuse_field::measure_hdf_db(
            companion.diffuse_field_cache.as_ref().unwrap(),
            48_000,
        )
        .unwrap();
        for ear in 0..2 {
            assert!((primary_hdf[ear][1] - companion_hdf[ear][1]).abs() < 0.01);
        }
        assert!(((primary_hdf[0][1] - primary_hdf[1][1])
            - (companion_hdf[0][1] - companion_hdf[1][1]))
            .abs()
            < 0.01);

        let raw_boundary = set.speaker_ir(0.0, 0.0).unwrap();
        let dense_raw = &set.raw_cache[0];
        assert!(
            raw_boundary.dry[12] < dense_raw.dry[12] * 0.71
                && raw_boundary.dry[12] > dense_raw.dry[12] * 0.69,
            "fixture must exercise the unaligned companion scale"
        );
        assert!(set.set_diffuse_field_enabled(true).unwrap());
        assert!(set.speaker_set.as_ref().unwrap().diffuse_field_enabled());
        let aligned_boundary = set.speaker_ir(0.0, 0.0).unwrap();
        let dense_aligned = &set.diffuse_field_cache.as_ref().unwrap()[0];
        let error = aligned_boundary
            .dry
            .iter()
            .zip(&dense_aligned.dry)
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            error < 2.0e-6,
            "dense/companion boundary switched by {error:.3e}"
        );
        let energy = |samples: &[f32]| samples.iter().map(|x| x * x).sum::<f32>();
        let ild = |ir: &StereoIr| {
            let taps = ir.dry.len() / 2;
            10.0 * (energy(&ir.dry[..taps]) / energy(&ir.dry[taps..])).log10()
        };
        assert!((ild(&aligned_boundary) - ild(dense_aligned)).abs() < 1.0e-4);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_speaker_anchor_uses_selected_geometry_without_losing_exact_anchors() {
        let make_ir = |azimuth, elevation, peak: usize| {
            let mut dry = vec![0.0; 128];
            dry[peak] = 1.0;
            dry[64 + peak + 2] = 0.7;
            StereoIr {
                azimuth,
                elevation,
                dry,
                wet: vec![0.0; 128],
            }
        };
        let make_set = |irs: Vec<StereoIr>| {
            let mut set = NativeHrtfSet::synthetic(irs.len(), 64, 0).unwrap();
            set.positions = std::sync::Arc::new(
                irs.iter()
                    .map(|ir| Position {
                        azimuth: ir.azimuth,
                        elevation: ir.elevation,
                        dry: String::new(),
                        wet: String::new(),
                    })
                    .collect(),
            );
            set.directional_grid = crate::directional::Grid::new(&irs)
                .with_historical_interpolation(&irs, true)
                .with_aligned_waveform_interpolation();
            set.cache = std::sync::Arc::new(irs);
            set.historical_interpolation = true;
            set.spatial_cues_active = true;
            set
        };
        let mut selected = make_set(vec![
            make_ir(30.0, -30.0, 12),
            make_ir(30.0, 0.0, 20),
            make_ir(-30.0, -30.0, 14),
            make_ir(-30.0, 0.0, 22),
        ]);
        let companion = make_set(vec![make_ir(30.0, 0.0, 25), make_ir(45.0, 45.0, 30)]);
        let exact_primary = selected.cache[1].dry.clone();
        let exact_companion = companion.cache[1].dry.clone();
        let old_horizontal = companion.cache[0].dry.clone();
        selected.speaker_set = Some(Box::new(companion));
        assert_eq!(selected.speaker_ir(30.0, 0.0).unwrap().dry, exact_primary);
        assert_eq!(
            selected.speaker_ir(45.0, 45.0).unwrap().dry,
            exact_companion
        );
        let lower = selected.speaker_ir(30.0, -20.0).unwrap();
        assert_eq!(
            lower.elevation, -20.0,
            "a below-ear virtual speaker must not silently become horizontal"
        );
        let (left, right) = selected
            .directional_grid
            .interpolate(&selected.cache, 30.0, -20.0);
        assert_eq!(lower.dry, [left, right].concat());
        assert_ne!(lower.dry, old_horizontal);
        // User room/legacy wet semantics are outside this bundled-cue correction.
        selected.spatial_cues_active = false;
        assert_eq!(
            selected.speaker_ir(30.0, -20.0).unwrap().dry,
            old_horizontal
        );
    }
    #[test]
    fn manifest_motion_policy_defaults_and_survives_layout_and_snapshot() {
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../mobile/assets/hrtf-restored/hrtf-dense");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(source.join("hrtf-set.json")).unwrap()).unwrap();
        for p in manifest["positions"].as_array_mut().unwrap() {
            for key in ["dry", "wet"] {
                p[key] = serde_json::json!(source.join(p[key].as_str().unwrap()).to_str().unwrap());
            }
        }
        let root = std::env::temp_dir().join(format!("sda-cue-motion-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hrtf-set.json");
        manifest["processing"]
            .as_object_mut()
            .unwrap()
            .remove("spatialCueMotion");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let baseline = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert!(baseline.attenuate_moving_spatial_cues());
        manifest["processing"]["spatialCueMotion"] = serde_json::json!("continuous");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let mut candidate = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert!(!candidate.attenuate_moving_spatial_cues());
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            candidate.configure_spatial_cues(layout).unwrap();
            assert!(candidate.spatial_cues_active());
            assert!(!candidate.clone().attenuate_moving_spatial_cues());
            assert!(
                !candidate
                    .preparation_snapshot()
                    .attenuate_moving_spatial_cues()
            );
            candidate.set_spatial_cue_gain(0.5).unwrap();
            assert!(!candidate.attenuate_moving_spatial_cues());
        }
        for value in [
            serde_json::json!("automatic"),
            serde_json::json!(true),
            serde_json::Value::Null,
        ] {
            manifest["processing"]["spatialCueMotion"] = value;
            std::fs::write(&path, manifest.to_string()).unwrap();
            assert!(NativeHrtfSet::load_calibrated(&path).is_err());
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn manifest_cue_window_survives_snapshot_layout_and_gain_updates() {
        use crate::spatial_cues::CueWindow;
        let source =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../mobile/assets/hrtf-restored/hrtf-dense");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(source.join("hrtf-set.json")).unwrap()).unwrap();
        for p in manifest["positions"].as_array_mut().unwrap() {
            for key in ["dry", "wet"] {
                p[key] = serde_json::json!(source.join(p[key].as_str().unwrap()).to_str().unwrap());
            }
        }
        let root = std::env::temp_dir().join(format!("sda-cue-window-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hrtf-set.json");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let mut short = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert_eq!(short.spatial_cue_window, CueWindow::Short35);
        manifest["processing"]["spatialCueWindow"] = serde_json::json!("extended80");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let mut long = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert_eq!(long.spatial_cue_window, CueWindow::Extended80);
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
            crate::vbap::LayoutId::Dolby7_1_4,
        ] {
            short.configure_spatial_cues(layout).unwrap();
            long.configure_spatial_cues(layout).unwrap();
            assert_eq!(
                long.mixed_speaker("Center", layout.as_str(), 0.0, 0.0, 0.0)
                    .unwrap(),
                short
                    .mixed_speaker("Center", layout.as_str(), 0.0, 0.0, 0.0)
                    .unwrap()
            );
            assert_ne!(
                long.mixed_speaker("Center", layout.as_str(), 0.0, 0.0, 0.04)
                    .unwrap(),
                short
                    .mixed_speaker("Center", layout.as_str(), 0.0, 0.0, 0.04)
                    .unwrap()
            );
            let snap = long.preparation_snapshot();
            assert_eq!(snap.spatial_cue_window, CueWindow::Extended80);
            assert!(std::sync::Arc::ptr_eq(
                long.room_profile.as_ref().unwrap(),
                snap.room_profile.as_ref().unwrap()
            ));
            long.set_spatial_cue_gain(0.4).unwrap();
            short.set_spatial_cue_gain(0.4).unwrap();
            assert_eq!(long.spatial_cue_window, CueWindow::Extended80);
        }
        manifest["processing"]["spatialCueWindow"] = serde_json::json!("unknown");
        std::fs::write(&path, manifest.to_string()).unwrap();
        assert!(NativeHrtfSet::load_calibrated(&path).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn manifest_interpolation_mode_matches_waveform_and_survives_snapshot() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/ios-experiments/fullheight-combined/hrtf-dense");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(source.join("hrtf-set.json")).unwrap()).unwrap();
        // Only fixture transport changes; waveform and triangle assets unchanged.
        for p in manifest["positions"].as_array_mut().unwrap() {
            for key in ["dry", "wet"] {
                p[key] = serde_json::json!(source.join(p[key].as_str().unwrap()).to_str().unwrap());
            }
        }
        let root = std::env::temp_dir().join(format!("sda-interpolator-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::copy(
            source.join("triangle-grid.json"),
            root.join("triangle-grid.json"),
        )
        .unwrap();
        let path = root.join("hrtf-set.json");
        manifest["processing"]["historicalInterpolationMode"] =
            serde_json::json!("aligned-waveform");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let expected = crate::directional::Grid::new_with_notch_guard(&set.cache, true)
            .with_historical_interpolation(&set.cache, true)
            .with_aligned_waveform_interpolation()
            .with_triangle_support(&root.join("triangle-grid.json"), &set.cache)
            .unwrap();
        let snapshot = set.preparation_snapshot();
        for (az, el) in [
            (0.0, 0.0),
            (17.0, 11.0),
            (-17.0, 11.0),
            (135.0, -45.0),
            (0.0, 90.0),
        ] {
            let pair = set.directional_grid.interpolate(&set.cache, az, el);
            assert_eq!(pair, expected.interpolate(&set.cache, az, el));
            assert_eq!(
                pair,
                snapshot
                    .directional_grid
                    .interpolate(&snapshot.cache, az, el)
            );
            assert!(pair.0.iter().chain(&pair.1).all(|v| v.is_finite()));
        }
        manifest["processing"]["historicalInterpolationMode"] =
            serde_json::json!("aligned-pairwise");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let mut consistent = NativeHrtfSet::load_calibrated(&path).unwrap();
        let expected = crate::directional::Grid::new_with_notch_guard(&consistent.cache, true)
            .with_historical_interpolation(&consistent.cache, true)
            .with_consistent_waveform_interpolation()
            .with_triangle_support(&root.join("triangle-grid.json"), &consistent.cache)
            .unwrap();
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            consistent.configure_spatial_cues(layout).unwrap();
            consistent.set_spatial_cue_gain(0.4).unwrap();
            let snapshot = consistent.preparation_snapshot();
            for (az, el) in [
                (0.0, 0.0),
                (17.0, 11.0),
                (-17.0, 11.0),
                (-125.0, 8.0),
                (135.0, -45.0),
                (0.0, 90.0),
            ] {
                let pair = consistent
                    .directional_grid
                    .interpolate(&consistent.cache, az, el);
                assert_eq!(pair, expected.interpolate(&consistent.cache, az, el));
                assert_eq!(
                    pair,
                    snapshot
                        .directional_grid
                        .interpolate(&snapshot.cache, az, el)
                );
                assert!(pair.0.iter().chain(&pair.1).all(|v| v.is_finite()));
            }
        }
        assert_ne!(
            consistent
                .directional_grid
                .interpolate(&consistent.cache, 17.0, 11.0),
            set.directional_grid.interpolate(&set.cache, 17.0, 11.0)
        );
        manifest["processing"]["historicalInterpolation"] = serde_json::json!(false);
        std::fs::write(&path, manifest.to_string()).unwrap();
        assert!(
            NativeHrtfSet::load_calibrated(&path)
                .unwrap_err()
                .contains("historicalInterpolationMode")
        );
        manifest["processing"]["historicalInterpolation"] = serde_json::json!(true);
        manifest["processing"]["historicalInterpolationMode"] = serde_json::json!("typo");
        std::fs::write(&path, manifest.to_string()).unwrap();
        assert!(
            NativeHrtfSet::load_calibrated(&path)
                .unwrap_err()
                .contains("historicalInterpolationMode")
        );
        // Missing mode remains the released spectral default, not this candidate.
        manifest["processing"]
            .as_object_mut()
            .unwrap()
            .remove("historicalInterpolationMode");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let baseline = NativeHrtfSet::load_calibrated(&path).unwrap();
        manifest["processing"]["historicalInterpolationMode"] = serde_json::json!("spectral");
        std::fs::write(&path, manifest.to_string()).unwrap();
        let explicit = NativeHrtfSet::load_calibrated(&path).unwrap();
        let a = baseline
            .directional_grid
            .interpolate(&baseline.cache, 17.0, 11.0);
        assert_eq!(
            a,
            explicit
                .directional_grid
                .interpolate(&explicit.cache, 17.0, 11.0)
        );
        assert_ne!(a, set.directional_grid.interpolate(&set.cache, 17.0, 11.0));
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(root.join("triangle-grid.json")).unwrap();
        std::fs::remove_dir(&root).unwrap();
    }
    #[test]
    fn preparation_snapshot_shares_measurements_and_preserves_directional_processing() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../web/public/hrtf-dense/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let mut settings = crate::cinema::Settings {
            enabled: true,
            direct_db: -1.5,
            ..Default::default()
        };
        settings.speakers.insert(
            "FrontLeft".into(),
            crate::cinema::SpeakerCalibration {
                gain_db: -2.0,
                delay_ms: 0.2,
                low_db: 1.0,
                high_db: -1.0,
            },
        );
        set.configure_cinema(settings, None);
        let snapshot = set.preparation_snapshot();
        assert!(std::sync::Arc::ptr_eq(&set.cache, &snapshot.cache));
        assert!(std::sync::Arc::ptr_eq(&set.positions, &snapshot.positions));
        assert!(std::sync::Arc::ptr_eq(
            &snapshot,
            &set.preparation_snapshot()
        ));
        assert!(snapshot.prepared.is_empty() && snapshot.speaker_prepared.is_empty());
        for diffuse in [0.0, 0.35] {
            let direction = crate::directional::Direction {
                perceptual_width: false,
                position: [-0.6, 0.8, 0.2],
                head: Some([0.0, 0.0, 0.1, 0.9949874]),
                diffuse,
                horizontal_only: false,
                width: 12.0,
                height: 3.0,
                depth: 0.2,
            };
            let gains = solver.pan(direction.position, 0.0);
            for amount in [0.0, 0.2] {
                let amounts = [amount; crate::vbap::MAX_BUS_COUNT];
                assert_eq!(
                    set.directional_dry_compact(direction, solver.layout(), gains, amounts)
                        .unwrap(),
                    snapshot
                        .directional_dry_compact(direction, solver.layout(), gains, amounts)
                        .unwrap()
                );
            }
        }
    }
    #[test]
    fn personal_sofa_preserves_bilateral_samples_without_invented_room() {
        let root = std::env::temp_dir().join(format!(
            "sda-personal-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut samples = vec![0.0_f32; 128];
        samples[18] = 1.0;
        samples[64 + 21] = 0.5;
        let bytes: Vec<u8> = samples.iter().flat_map(|x| x.to_le_bytes()).collect();
        std::fs::write(root.join("ir.f32"), bytes).unwrap();
        let mut manifest = serde_json::json!({"sampleRate":48000,"calibrationVersion":0,
            "personalSofaVersion":1,"completeSubject":true,"subjectId":"personal-test",
            "processing":{"calibrated":false,"preserveMeasurements":true},
            "positions":[{"azimuth":30.0,"elevation":0.0,"dry":"ir.f32","wet":"ir.f32"}]});
        std::fs::write(root.join("hrtf-set.json"), manifest.to_string()).unwrap();
        let set = NativeHrtfSet::load_calibrated(&root.join("hrtf-set.json")).unwrap();
        for weight in [0.0, 0.04, 1.0] {
            let (_, _, left, right) = set.mixed_nearest(30.0, 0.0, weight).unwrap();
            assert_eq!(&left[..64], &samples[..64]);
            assert_eq!(&right[..64], &samples[64..]);
        }
        manifest["personalSofaVersion"] = serde_json::json!(null);
        std::fs::write(root.join("hrtf-set.json"), manifest.to_string()).unwrap();
        assert!(NativeHrtfSet::load_calibrated(&root.join("hrtf-set.json")).is_err());
        manifest["parametricHrtfVersion"] = serde_json::json!(1);
        manifest["processing"]["preserveSamples"] = serde_json::json!(true);
        manifest["processing"]["preserveMeasurements"] = serde_json::json!(false);
        std::fs::write(
            root.join("hrtf-set.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let generated = NativeHrtfSet::load_calibrated(&root.join("hrtf-set.json")).unwrap();
        assert_eq!(generated.cache[0].dry, set.cache[0].dry);

        // A room has its own direct response; it must not replace the personal one.
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Stereo2_0);
        let room = std::sync::Arc::new(crate::cinema::RoomProfile {
            version: 1,
            name: "test room".into(),
            source: "synthetic test".into(),
            license: "test".into(),
            measurement: "test".into(),
            sample_rate: 48000,
            layout: "2.0".into(),
            simulation: None,
            speakers: crate::vbap::speakers(solver.layout())
                .iter()
                .map(|spk| {
                    let mut dl = vec![0.0; 512];
                    dl[128] = 0.1;
                    let dr = dl.clone();
                    let mut rl = dl.clone();
                    let mut rr = dr.clone();
                    rl[400] = 0.1;
                    rr[400] = 0.05;
                    crate::cinema::RoomSpeaker {
                        name: spk.name.into(),
                        azimuth: spk.azimuth,
                        elevation: spk.elevation,
                        onset_sample: 128,
                        direct_left: dl,
                        direct_right: dr,
                        room_left: rl,
                        room_right: rr,
                    }
                })
                .collect(),
        });
        let settings = crate::cinema::Settings {
            enabled: true,
            ..Default::default()
        };
        let mut a = generated.clone();
        a.configure_cinema(settings.clone(), Some(room.clone()));
        let full = a
            .mixed_speaker("FrontLeft", "2.0", 30.0, 0.0, 0.04)
            .unwrap();
        let dry = a.mixed_speaker("FrontLeft", "2.0", 30.0, 0.0, 0.0).unwrap();
        assert_eq!(&dry.0[..64], &samples[..64]);
        assert_eq!(&dry.1[..64], &samples[64..]);
        assert_eq!(&full.0[..64], &samples[..64]);
        assert_eq!(&full.1[..64], &samples[64..]);
        assert_eq!(full.0[290], 0.1);
        assert_eq!(full.1[290], 0.05);
        assert_eq!(full.0[128], 0.0, "old room direct must be removed");
        let mut b = a.clone();
        b.subject_id = Some("personal-other".into());
        for ir in std::sync::Arc::make_mut(&mut b.cache).iter_mut() {
            let n = ir.dry.len() / 2;
            let mut swapped = ir.dry[n..].to_vec();
            swapped.extend_from_slice(&ir.dry[..n]);
            ir.dry = swapped.clone();
            ir.wet = swapped;
        }
        let render = |set: NativeHrtfSet, object: bool| {
            let mut engine = crate::Engine::new(48000, 2);
            engine.set_layout(crate::vbap::LayoutId::Stereo2_0).unwrap();
            engine.cinema = settings.clone();
            engine.room_profile = Some(room.clone());
            engine.replace_hrtf(set, 0.04).unwrap();
            engine.paused = false;
            engine.output_active = true;
            let pcm: Vec<f32> = (0..8192).map(|i| 0.01 * (i as f32 * 0.173).sin()).collect();
            let mut source = crate::Source {
                kind: if object {
                    crate::SourceKind::Object
                } else {
                    crate::SourceKind::Bed
                },
                bed_label: (!object).then(|| "FrontLeft".into()),
                gain: 1.0,
                target_gain: 1.0,
                availability: 1.0,
                availability_target: 1.0,
                ..Default::default()
            };
            crate::Engine::set_source_route(
                &mut source,
                crate::bed_route("FrontLeft", &engine.vbap),
                0,
            );
            source.samples.write(0, 0, &pcm);
            engine.sources.insert("test".into(), source);
            engine.set_direct_objects(object).unwrap();
            let mut out = vec![0.0; 16384];
            engine.render_into(&mut out, 2);
            assert!(out.iter().all(|v| v.is_finite()));
            out
        };
        for object in [false, true] {
            let left = render(a.clone(), object);
            let right = render(b.clone(), object);
            let energy: f32 = left[8192..].iter().map(|v| v * v).sum();
            let delta: f32 = left[8192..]
                .iter()
                .zip(&right[8192..])
                .map(|(a, b)| (a - b) * (a - b))
                .sum();
            assert!(
                energy > 1e-8 && delta / energy > 0.1,
                "personal response must change final PCM, object={object}"
            );
            eprintln!(
                "personal HRTF offline output object={object} difference/energy={:.4}",
                delta / energy
            );
        }
        // Replace a personal response after rendering has started: keep the clock,
        // source PCM and play state, and observe the new response in subsequent PCM.
        for object in [false, true] {
            let live = |swap: bool| {
                let mut e = crate::Engine::new(48000, 2);
                e.set_layout(crate::vbap::LayoutId::Stereo2_0).unwrap();
                e.cinema = settings.clone();
                e.room_profile = Some(room.clone());
                e.replace_hrtf(a.clone(), 0.04).unwrap();
                e.paused = false;
                e.output_active = true;
                let mut source = crate::Source {
                    kind: if object {
                        crate::SourceKind::Object
                    } else {
                        crate::SourceKind::Bed
                    },
                    gain: 1.0,
                    target_gain: 1.0,
                    availability: 1.0,
                    availability_target: 1.0,
                    ..Default::default()
                };
                crate::Engine::set_source_route(
                    &mut source,
                    crate::bed_route("FrontLeft", &e.vbap),
                    0,
                );
                let pcm: Vec<f32> = (0..16384)
                    .map(|i| 0.01 * (i as f32 * 0.173).sin())
                    .collect();
                source.samples.write(0, 0, &pcm);
                e.sources.insert("live".into(), source);
                e.set_direct_objects(object).unwrap();
                e.render_into(&mut vec![0.0; 8192], 2);
                let clock = e.sample_pos;
                assert!(clock > 0);
                if swap {
                    e.replace_hrtf(b.clone(), 0.04).unwrap();
                }
                assert_eq!(e.sample_pos, clock);
                assert!(!e.paused);
                assert!(e.sources.contains_key("live"));
                let mut out = vec![0.0; 16384];
                e.render_into(&mut out, 2);
                assert!(e.sample_pos > clock);
                assert!(out.iter().all(|v| v.is_finite()));
                out
            };
            let unchanged = live(false);
            let switched = live(true);
            let energy: f32 = unchanged[8192..].iter().map(|v| v * v).sum();
            let delta: f32 = unchanged[8192..]
                .iter()
                .zip(&switched[8192..])
                .map(|(a, b)| (a - b) * (a - b))
                .sum();
            assert!(
                energy > 1e-8 && delta / energy > 0.1,
                "live personal switch must affect PCM, object={object}"
            );
        }
        let mut engine = crate::Engine::new(48000, 2);
        engine.set_layout(crate::vbap::LayoutId::Stereo2_0).unwrap();
        engine.replace_hrtf(a.clone(), 0.04).unwrap();
        let previous = engine.active_hrtf_set.as_ref().unwrap().subject_id.clone();
        engine.cinema = settings;
        let mut invalid = (*room).clone();
        invalid.speakers.clear();
        engine.room_profile = Some(std::sync::Arc::new(invalid));
        assert!(engine.replace_hrtf(b, 0.9).is_err());
        assert_eq!(
            engine.active_hrtf_set.as_ref().unwrap().subject_id,
            previous
        );
        assert_eq!(engine.hrtf_wet_weight, 0.04);
        assert!(engine.bus_renderer.is_some());

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ku100_reflection_stages_preserve_direct_and_separate_actual_room_tail() {
        use crate::cinema::{ReflectionMode, Settings};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public");
        for name in ["hrtf-raw", "hrtf"] {
            let mut set =
                NativeHrtfSet::load_calibrated(&root.join(name).join("hrtf-set.json")).unwrap();
            let ir = set.nearest(30.0, 0.0).unwrap();
            let baseline = set
                .mixed_speaker("FrontLeft", "7.1.4", 30.0, 0.0, 0.04)
                .unwrap();
            let mut outputs = Vec::new();
            for mode in [
                ReflectionMode::Direct,
                ReflectionMode::Early,
                ReflectionMode::Full,
            ] {
                set.configure_cinema(
                    Settings {
                        enabled: true,
                        reflection_mode: mode,
                        ..Default::default()
                    },
                    None,
                );
                outputs.push(
                    set.mixed_speaker("FrontLeft", "7.1.4", 30.0, 0.0, 0.04)
                        .unwrap(),
                );
            }
            let dry_len = ir.dry.len() / 2;
            for (ear, dry) in [&ir.dry[..dry_len], &ir.dry[dry_len..]].iter().enumerate() {
                let channels: Vec<&Vec<f32>> = outputs
                    .iter()
                    .map(|p| if ear == 0 { &p.0 } else { &p.1 })
                    .collect();
                assert_eq!(&channels[0][..dry_len], *dry);
                assert!(channels[0][dry_len..].iter().all(|v| *v == 0.0));
                assert!(channels[1][2768..].iter().all(|v| *v == 0.0));
                assert!(channels[2][2768..].iter().any(|v| v.abs() > 1e-8));
                assert!(
                    channels[1]
                        .iter()
                        .zip(channels[0])
                        .any(|(a, b)| (a - b).abs() > 1e-8)
                );
            }
            assert_eq!(
                outputs[2], baseline,
                "full stage must keep the existing room amount"
            );
        }
    }

    #[test]
    fn raw_ku100_preserves_samples_and_room_tail() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public");
        for name in ["hrtf-raw", "hrtf-dense-raw"] {
            let set =
                NativeHrtfSet::load_calibrated(&root.join(name).join("hrtf-set.json")).unwrap();
            let original = set.nearest(0.0, 0.0).unwrap();
            assert_eq!(original.dry.len(), 512);
            assert_eq!(original.wet.len(), 28800);
            let (_, _, left, right) = set.mixed_nearest(0.0, 0.0, 0.0).unwrap();
            assert_eq!(&left[..256], &original.dry[..256]);
            assert_eq!(&right[..256], &original.dry[256..]);
            assert!(left[256..].iter().all(|v| *v == 0.0));
            let (_, _, wet_left, wet_right) = set.mixed_nearest(0.0, 0.0, 1.0).unwrap();
            for i in 0..14400 {
                assert!((wet_left[i] - original.wet[i]).abs() < 1e-6);
                assert!((wet_right[i] - original.wet[14400 + i]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn ku100_notch_guard_covers_complete_standard_and_dense_measurement_sets() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public");
        for name in ["hrtf", "hrtf-dense"] {
            let set =
                NativeHrtfSet::load_calibrated(&root.join(name).join("hrtf-set.json")).unwrap();
            assert!(set.directional_grid.ku100_notch_guard_enabled(), "{name}");
        }
        let other =
            NativeHrtfSet::load_calibrated(&root.join("hrtf-h13").join("hrtf-set.json")).unwrap();
        assert!(!other.directional_grid.ku100_notch_guard_enabled());
    }

    #[test]
    fn active_room_keeps_output_alignment_when_monitor_controls_are_bypassed() {
        let mut response = vec![0.0_f32; 512];
        response[128] = 1.0;
        let room = std::sync::Arc::new(crate::cinema::RoomProfile {
            version: 1,
            name: "alignment fixture".into(),
            source: "test".into(),
            license: "test".into(),
            measurement: "dummy-head".into(),
            sample_rate: 48_000,
            layout: "2.0".into(),
            simulation: None,
            speakers: vec![crate::cinema::RoomSpeaker {
                name: "FrontLeft".into(),
                azimuth: 30.0,
                elevation: 0.0,
                onset_sample: 128,
                direct_left: response.clone(),
                direct_right: response.clone(),
                room_left: response.clone(),
                room_right: response,
            }],
        });
        let mut settings = crate::cinema::Settings {
            enabled: true,
            ..Default::default()
        };
        settings.monitor.outputs.insert(
            "FrontLeft".into(),
            crate::monitor::Output {
                trim_db: -6.0,
                delay_ms: 1.0,
                invert: true,
                muted: true,
            },
        );
        let mut set = NativeHrtfSet::synthetic(1, 512, 512).unwrap();
        set.configure_cinema(settings.clone(), Some(room.clone()));

        let (left, right) = set
            .mixed_speaker("FrontLeft", "2.0", 30.0, 0.0, 0.0)
            .unwrap();
        assert!(left[..176].iter().all(|sample| *sample == 0.0));
        assert!((left[176] - crate::cinema::db(-6.0)).abs() < 1e-6);
        assert!((right[176] - crate::cinema::db(-6.0)).abs() < 1e-6);
        assert!(
            set.speaker_filter_len() >= 560,
            "room alignment delay must fit in the FIR"
        );
        assert_eq!(
            set.output_filter("FrontLeft", "7.1.4", (vec![1.0], vec![1.0])),
            (vec![1.0], vec![1.0])
        );

        settings.monitor.enabled = true;
        set.configure_cinema(settings, Some(room));
        let (left, right) = set
            .mixed_speaker("FrontLeft", "2.0", 30.0, 0.0, 0.0)
            .unwrap();
        assert!(
            left.iter().all(|sample| *sample == 0.0),
            "monitor mute must still apply when monitoring is enabled"
        );
        assert!(right.iter().all(|sample| *sample == 0.0));
    }
}
#[cfg(test)]
mod simulated_room_balance_tests {
    use super::*;
    #[test]
    fn ideal_room_preserves_selected_direct_balance_and_matches_reflection_reference() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public/hrtf/hrtf-set.json");
        let base = NativeHrtfSet::load_calibrated(&root).unwrap();
        for (name, az, scale) in [
            ("FrontLeft", 30.0, 2.0),
            ("RearLeft", 150.0, 0.25),
            ("RearRight", -150.0, 0.5),
        ] {
            let ir = base.nearest(az, 0.0).unwrap();
            let n = ir.dry.len() / 2;
            let length = n + 2048;
            let mut dl = vec![0.0; length];
            let mut dr = dl.clone();
            for i in 0..n {
                dl[i] = ir.dry[i] * scale;
                dr[i] = ir.dry[n + i] * scale;
            }
            let peak = |v: &[f32]| {
                v.iter()
                    .enumerate()
                    .max_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                    .unwrap()
                    .0
            };
            let onset = peak(&dl).min(peak(&dr));
            let mut rl = dl.clone();
            let mut rr = dr.clone();
            rl[n + 1000] = 0.01 * scale;
            rr[n + 1000] = 0.02 * scale;
            let room = std::sync::Arc::new(crate::cinema::RoomProfile {
                version: 1,
                name: "ideal test".into(),
                source: "test".into(),
                license: "test".into(),
                measurement: "simulated".into(),
                sample_rate: 48000,
                layout: "7.1.4".into(),
                simulation: Some(serde_json::json!({"sourceModel":"ideal-omnidirectional"})),
                speakers: vec![crate::cinema::RoomSpeaker {
                    name: name.into(),
                    azimuth: az as f32,
                    elevation: 0.0,
                    onset_sample: onset,
                    direct_left: dl,
                    direct_right: dr,
                    room_left: rl,
                    room_right: rr,
                }],
            });
            let mut set = base.clone();
            set.configure_cinema(
                crate::cinema::Settings {
                    enabled: true,
                    ..Default::default()
                },
                Some(room),
            );
            let direct = set.mixed_speaker(name, "7.1.4", az, 0.0, 0.0).unwrap();
            assert_eq!(&direct.0[..n], &ir.dry[..n]);
            assert_eq!(&direct.1[..n], &ir.dry[n..]);
            let full = set.mixed_speaker(name, "7.1.4", az, 0.0, 0.04).unwrap();
            assert_eq!(&full.0[..n], &ir.dry[..n]);
            assert_eq!(&full.1[..n], &ir.dry[n..]);
            assert!((full.0[n + 1000] - 0.01).abs() < 1e-6);
            assert!((full.1[n + 1000] - 0.02).abs() < 1e-6);
        }
    }
}

#[cfg(test)]
mod subject_dense_tests {
    use super::*;
    #[test]
    fn dense_subjects_use_exact_speaker_measurements_and_fallback_for_missing_anchors() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public");
        for head in std::iter::once("d2".to_string()).chain((3..=20).map(|n| format!("h{n}"))) {
            let dense = NativeHrtfSet::load_calibrated(
                &root.join(format!("hrtf-{head}-dense/hrtf-set.json")),
            )
            .unwrap();
            assert_eq!(dense.subject_id.as_deref(), Some(head.as_str()));
            assert_eq!(dense.positions.len(), 61);
            let standard = dense.speaker_set.as_ref().unwrap();
            assert_eq!(standard.subject_id, dense.subject_id);
            assert_eq!(standard.positions.len(), 17);
            assert!(
                dense
                    .cache
                    .iter()
                    .all(|ir| ir.dry.iter().chain(&ir.wet).all(|x| x.is_finite()))
            );
            // 70 degrees is present only in the dense 61-point subject set;
            // the standard 17-point speaker anchors must fall back to a neighbor.
            assert_eq!(dense.nearest(70.0, 0.0).unwrap().azimuth, 70.0);
            assert_ne!(standard.nearest(70.0, 0.0).unwrap().azimuth, 70.0);

            for (name, azimuth) in [
                ("FrontLeft", 30.0),
                ("Center", 0.0),
                ("SurroundLeft", 110.0),
            ] {
                assert!(dense.has_exact_measurement(azimuth, 0.0));
                let ir = dense.nearest(azimuth, 0.0).unwrap();
                let dry = ir.dry.len() / 2;
                let wet = ir.wet.len() / 2;
                let mut expected = dense.cinema.mix(
                    (&ir.dry[..dry], &ir.dry[dry..]),
                    (&ir.wet[..wet], &ir.wet[wet..]),
                    0.04,
                    128,
                );
                expected.0.resize(dense.speaker_filter_len(), 0.0);
                expected.1.resize(dense.speaker_filter_len(), 0.0);
                assert_eq!(
                    dense
                        .mixed_speaker(name, "5.1", azimuth, 0.0, 0.04)
                        .unwrap(),
                    expected,
                    "{head} {name}"
                );
            }

            assert!(!dense.has_exact_measurement(45.0, 45.0));
            let fallback = dense
                .mixed_speaker("TopFrontLeft", "7.1.4", 45.0, 45.0, 0.04)
                .unwrap();
            let expected = standard
                .mixed_speaker("TopFrontLeft", "7.1.4", 45.0, 45.0, 0.04)
                .unwrap();
            assert_eq!(
                fallback, expected,
                "{head} absent dense anchor must use standard HRTF"
            );
        }
    }
    #[test]
    fn rear_measured_directions_and_azimuth_wrap_preserve_direct_responses() {
        let set = NativeHrtfSet::load_calibrated(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../mobile/assets/hrtf-mobile-direct/hrtf-set.json"),
        )
        .unwrap();
        for ir in set.cache.iter().filter(|ir| ir.azimuth.abs() >= 120.0) {
            let (l, r) = set
                .directional_grid
                .interpolate(&set.cache, ir.azimuth, ir.elevation);
            let n = ir.dry.len() / 2;
            assert_eq!(&l[..n], &ir.dry[..n]);
            assert_eq!(&r[..n], &ir.dry[n..]);
            assert!(l[n..].iter().chain(&r[n..]).all(|v| *v == 0.0));
        }
        for el in [0.0, 15.0, 17.5, 25.0, 45.0] {
            for az in [120.0, 150.0, 179.999, 180.0, 180.001, 210.0, 240.0] {
                let a = set.directional_grid.interpolate(&set.cache, az, el);
                let b = set.directional_grid.interpolate(&set.cache, az - 360.0, el);
                let error =
                    a.0.iter()
                        .chain(&a.1)
                        .zip(b.0.iter().chain(&b.1))
                        .map(|(a, b)| (a - b).abs())
                        .fold(0.0_f32, f32::max);
                assert!(
                    error < 1e-6,
                    "rear azimuth wrap changed filter: {az}, {el}, {error}"
                );
            }
        }
    }

    #[test]
    fn mobile_direct_objects_and_bed_have_no_room_tail() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-mobile-direct/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        assert_eq!(set.simulation_shape(), (128, 256, 1));
        assert_eq!(
            set.speaker_filter_len(),
            256 + crate::directional::INTERPOLATION_TAIL
        );
        assert!(set.speaker_set.is_none());
        for ir in set.cache.iter() {
            let (l, r) = set.mixed_direction(ir.azimuth, ir.elevation, 1.0).unwrap();
            assert_eq!(l, ir.dry[..256]);
            assert_eq!(r, ir.dry[256..]);
        }
        let before = set.mixed_speaker("Center", "7.1.4", 0.0, 0.0, 0.0).unwrap();
        let mut cinema = crate::cinema::Settings::default();
        cinema.enabled = true;
        cinema.direct_db = -12.0;
        set.configure_cinema(cinema, None);
        assert!(!set.cinema.enabled);
        assert_eq!(
            before,
            set.mixed_speaker("Center", "7.1.4", 0.0, 0.0, 1.0).unwrap()
        );
        for (az, el) in [
            (0.0, 0.0),
            (30.0, 0.0),
            (-110.0, 0.0),
            (45.0, 45.0),
            (-30.0, 30.0),
        ] {
            let actual = set.mixed_speaker("channel", "7.1.4", az, el, 1.0).unwrap();
            // Compare the complete interpolation, not a truncated copy: the
            // fractional-delay tail is direct sound, not room reverberation.
            let (l, r) = set.directional_grid.interpolate(&set.cache, az, el);
            assert_eq!(actual, (l, r));
            assert!(actual.0.iter().chain(&actual.1).all(|v| v.is_finite()));
        }
    }
    #[test]
    fn spatial_cue_gain_scales_only_residual_for_both_layouts() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            let mut full = NativeHrtfSet::load_calibrated(&path).unwrap();
            full.spatial_cue_gain = 1.0;
            let mut reduced = full.clone();
            reduced.spatial_cue_gain = 0.5;
            full.configure_spatial_cues(layout).unwrap();
            reduced.configure_spatial_cues(layout).unwrap();
            let profile = full.room_profile.as_ref().unwrap();
            for speaker in &profile.speakers {
                let render = |set: &NativeHrtfSet, wet| {
                    set.mixed_speaker(
                        &speaker.name,
                        &profile.layout,
                        speaker.azimuth as f64,
                        speaker.elevation as f64,
                        wet,
                    )
                    .unwrap()
                };
                let dry = render(&full, 0.0);
                assert_eq!(dry, render(&reduced, 0.0));
                let a = render(&full, 0.04);
                let b = render(&reduced, 0.04);
                for ((d, a), b) in dry
                    .0
                    .iter()
                    .chain(&dry.1)
                    .zip(a.0.iter().chain(&a.1))
                    .zip(b.0.iter().chain(&b.1))
                {
                    assert!((b - (d + (a - d) * 0.5)).abs() < 1e-6);
                }
                assert!(b.0.iter().zip(&dry.0).any(|(b, d)| b != d));
            }
        }
    }

    #[test]
    fn prepared_spectral_motion_matches_time_domain_filter_and_transition() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        set.configure_spatial_cues(crate::vbap::LayoutId::Dolby7_1_4)
            .unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let yaw = |degrees: f32| {
            let angle = degrees.to_radians() / 2.0;
            Some([0.0, 0.0, angle.sin(), angle.cos()])
        };
        let directions = [
            (
                crate::directional::Direction {
                    perceptual_width: false,
                    position: [0.3, 0.8, 0.2],
                    head: yaw(17.0),
                    diffuse: 0.0,
                    horizontal_only: false,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                },
                0.37,
            ),
            (
                crate::directional::Direction {
                    perceptual_width: false,
                    position: [0.2, 0.3, -0.9],
                    head: yaw(41.0),
                    diffuse: 0.0,
                    horizontal_only: false,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                },
                1.0,
            ),
            (
                crate::directional::Direction {
                    perceptual_width: false,
                    position: [0.0, 1.0, 0.0],
                    head: None,
                    diffuse: 0.0,
                    horizontal_only: false,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                },
                0.5,
            ),
            (
                crate::directional::Direction {
                    perceptual_width: false,
                    position: [0.0, -1.0, 0.0],
                    head: None,
                    diffuse: 0.0,
                    horizontal_only: false,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                },
                0.0,
            ),
            (
                crate::directional::Direction {
                    perceptual_width: false,
                    position: [0.0, 0.5, -0.866_025_4],
                    head: None,
                    diffuse: 0.0,
                    horizontal_only: false,
                    width: 0.0,
                    height: 0.0,
                    depth: 0.0,
                },
                0.6,
            ),
        ];
        let amounts = [0.0; crate::vbap::MAX_BUS_COUNT];
        let routes: Vec<_> = directions
            .into_iter()
            .map(|(direction, gain_scale)| {
                let gains = solver.pan(direction.position, 0.0).map(|gain| gain * gain_scale);
                let prepared = set
                    .directional_prepared_taps(
                        direction,
                        solver.layout(),
                        gains,
                        amounts,
                    )
                    .unwrap()
                    .expect("point route must use direct spectral preparation");
                let pair = set
                    .directional_dry_compact(direction, solver.layout(), gains, amounts)
                    .unwrap();
                let expected = crate::convolution::PreparedStereoFilter::from_pair(
                    &pair.0,
                    &pair.1,
                    crate::convolution::DEFAULT_PARTITION,
                );
                (prepared, pair, expected)
            })
            .collect();
        let partition = crate::convolution::DEFAULT_PARTITION;
        let input: Vec<_> = (0..partition)
            .map(|index| ((index as f32 * 0.071).sin() * 0.07) as f32)
            .collect();
        for (prepared, pair, expected) in &routes {
            let mut actual = crate::convolution::StereoPartitionedConvolver::new(
                &[0.0],
                &[0.0],
                partition,
            )
            .unwrap();
            actual.set_packed_time(prepared.clone());
            let mut asynchronous = crate::convolution::StereoPartitionedConvolver::new(
                &[0.0],
                &[0.0],
                partition,
            )
            .unwrap();
            asynchronous.set_prepared_filter(prepared.clone().into_prepared_filter(partition));
            let mut reference = crate::convolution::StereoPartitionedConvolver::new(
                &pair.0,
                &pair.1,
                partition,
            )
            .unwrap();
            assert!(reference.accepts_prepared_filter(expected));
            let (mut al, mut ar) = (vec![0.0; partition], vec![0.0; partition]);
            let (mut ml, mut mr) = (vec![0.0; partition], vec![0.0; partition]);
            let (mut rl, mut rr) = (vec![0.0; partition], vec![0.0; partition]);
            actual.process_block(&input, &mut al, &mut ar).unwrap();
            asynchronous
                .process_block(&input, &mut ml, &mut mr)
                .unwrap();
            reference
                .process_block(&input, &mut rl, &mut rr)
                .unwrap();
            assert_eq!(al, rl, "left channel differs for a stationary route");
            assert_eq!(ar, rr, "right channel differs for a stationary route");
            assert_eq!(ml, rl, "materialized left channel differs from taps");
            assert_eq!(mr, rr, "materialized right channel differs from taps");
        }
        let mut direct = crate::convolution::StereoPartitionedConvolver::new(
            &[0.0],
            &[0.0],
            partition,
        )
        .unwrap();
        direct.set_packed_time(routes[0].0.clone());
        let mut reference = crate::convolution::StereoPartitionedConvolver::new(
            &routes[0].1.0,
            &routes[0].1.1,
            partition,
        )
        .unwrap();
        for _ in 0..2 {
            let (mut dl, mut dr) = (vec![0.0; partition], vec![0.0; partition]);
            let (mut rl, mut rr) = (vec![0.0; partition], vec![0.0; partition]);
            direct.process_block(&input, &mut dl, &mut dr).unwrap();
            reference
                .process_block(&input, &mut rl, &mut rr)
                .unwrap();
        }
        direct.transition_to_packed_time(
            routes[1].0.clone(),
            crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
        );
        reference.transition_to_pair(
            &routes[1].1.0,
            &routes[1].1.1,
            crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
        );
        for _ in 0..3 {
            let (mut dl, mut dr) = (vec![0.0; partition], vec![0.0; partition]);
            let (mut rl, mut rr) = (vec![0.0; partition], vec![0.0; partition]);
            direct.process_block(&input, &mut dl, &mut dr).unwrap();
            reference
                .process_block(&input, &mut rl, &mut rr)
                .unwrap();
            assert_eq!(dl, rl, "left channel differs during a filter transition");
            assert_eq!(dr, rr, "right channel differs during a filter transition");
        }
        let mut retarget = crate::convolution::StereoPartitionedConvolver::new(
            &[0.0],
            &[0.0],
            partition,
        )
        .unwrap();
        retarget.set_packed_time(routes[0].0.clone());
        let mut retarget_reference = crate::convolution::StereoPartitionedConvolver::new(
            &routes[0].1.0,
            &routes[0].1.1,
            partition,
        )
        .unwrap();
        retarget.transition_to_packed_time(routes[1].0.clone(), 2 * partition);
        retarget_reference.transition_to_pair(&routes[1].1.0, &routes[1].1.1, 2 * partition);
        let (mut dl, mut dr) = (vec![0.0; partition], vec![0.0; partition]);
        let (mut rl, mut rr) = (vec![0.0; partition], vec![0.0; partition]);
        retarget.process_block(&input, &mut dl, &mut dr).unwrap();
        retarget_reference
            .process_block(&input, &mut rl, &mut rr)
            .unwrap();
        assert_eq!(dl, rl);
        assert_eq!(dr, rr);
        retarget.transition_to_packed_time(
            routes[3].0.clone(),
            crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
        );
        retarget_reference.transition_to_pair(
            &routes[3].1.0,
            &routes[3].1.1,
            crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
        );
        for _ in 0..2 {
            let (mut dl, mut dr) = (vec![0.0; partition], vec![0.0; partition]);
            let (mut rl, mut rr) = (vec![0.0; partition], vec![0.0; partition]);
            retarget.process_block(&input, &mut dl, &mut dr).unwrap();
            retarget_reference
                .process_block(&input, &mut rl, &mut rr)
                .unwrap();
            assert_eq!(dl, rl, "left channel differs during a recycled transition");
            assert_eq!(dr, rr, "right channel differs during a recycled transition");
        }
    }

    #[test]
    fn prepared_spectral_motion_falls_back_for_post_processed_routes() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        let set = NativeHrtfSet::load_calibrated(&path).unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let base = crate::directional::Direction {
            perceptual_width: false,
            position: [0.0, 1.0, 0.0],
            head: None,
            diffuse: 0.0,
            horizontal_only: false,
            width: 0.0,
            height: 0.0,
            depth: 0.0,
        };
        let gains = solver.pan(base.position, 0.0);
        let amounts = [0.0; crate::vbap::MAX_BUS_COUNT];
        assert!(set
            .directional_prepared_taps(base, solver.layout(), gains, amounts)
            .unwrap()
            .is_some());
        assert!(set
            .directional_prepared_taps(
                crate::directional::Direction { diffuse: 0.2, ..base },
                solver.layout(),
                gains,
                amounts,
            )
            .unwrap()
            .is_none());
        assert!(set
            .directional_prepared_taps(
                crate::directional::Direction { width: 0.2, ..base },
                solver.layout(),
                gains,
                amounts,
            )
            .unwrap()
            .is_none());
        let mut focused = amounts;
        focused[0] = 0.25;
        assert!(set
            .directional_prepared_taps(base, solver.layout(), gains, focused)
            .unwrap()
            .is_none());
        let mut isolated = set;
        isolated.front_ear_isolation = true;
        assert!(isolated
            .directional_prepared_taps(base, solver.layout(), gains, amounts)
            .unwrap()
            .is_none());
    }

    #[test]
    #[ignore = "offline moving-filter preparation benchmark; run in release mode"]
    fn benchmark_moving_prepared_filter_updates() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
        let mut set = NativeHrtfSet::load_calibrated(&path).unwrap();
        set.configure_spatial_cues(crate::vbap::LayoutId::Dolby7_1_4)
            .unwrap();
        let solver = crate::vbap::VbapSolver::with_layout(crate::vbap::LayoutId::Dolby7_1_4);
        let amounts = [0.0; crate::vbap::MAX_BUS_COUNT];
        let routes: Vec<_> = (0..4000)
            .map(|index| {
                let azimuth = (index as f64 * 137.507764).rem_euclid(360.0) - 180.0;
                let elevation = ((index % 179) as f64) - 89.0;
                let az = azimuth.to_radians();
                let el = elevation.to_radians();
                let position = [
                    (-az.sin() * el.cos()) as f32,
                    (az.cos() * el.cos()) as f32,
                    el.sin() as f32,
                ];
                let gains = solver.pan(position, 0.0);
                (
                    crate::directional::Direction {
                        perceptual_width: false,
                        position,
                        head: None,
                        diffuse: 0.0,
                        horizontal_only: false,
                        width: 0.0,
                        height: 0.0,
                        depth: 0.0,
                    },
                    gains,
                )
            })
            .collect();
        for (direction, gains) in routes.iter().take(64) {
            std::hint::black_box(
                set.directional_dry_compact(*direction, solver.layout(), *gains, amounts)
                    .unwrap(),
            );
            std::hint::black_box(
                set.directional_prepared_taps(*direction, solver.layout(), *gains, amounts)
                    .unwrap(),
            );
        }
        let run_old = || {
            let started = std::time::Instant::now();
            for (direction, gains) in &routes {
                let pair = set
                    .directional_dry_compact(*direction, solver.layout(), *gains, amounts)
                    .unwrap();
                std::hint::black_box(crate::convolution::PreparedStereoFilter::from_pair(
                    &pair.0,
                    &pair.1,
                    crate::convolution::DEFAULT_PARTITION,
                ));
            }
            started.elapsed()
        };
        let run_new = || {
            let started = std::time::Instant::now();
            for (direction, gains) in &routes {
                let taps = set
                    .directional_prepared_taps(*direction, solver.layout(), *gains, amounts)
                    .unwrap()
                    .unwrap();
                std::hint::black_box(
                    taps.into_prepared_filter(crate::convolution::DEFAULT_PARTITION),
                );
            }
            started.elapsed()
        };
        let mut old_samples = Vec::new();
        let mut new_samples = Vec::new();
        for round in 0..4 {
            if round % 2 == 0 {
                old_samples.push(run_old());
                new_samples.push(run_new());
            } else {
                new_samples.push(run_new());
                old_samples.push(run_old());
            }
        }
        old_samples.sort();
        new_samples.sort();
        let old = old_samples[old_samples.len() / 2];
        let new = new_samples[new_samples.len() / 2];
        let mut old_convolver = crate::convolution::StereoPartitionedConvolver::new(
            &[0.0],
            &[0.0],
            crate::convolution::DEFAULT_PARTITION,
        )
        .unwrap();
        let mut new_convolver = crate::convolution::StereoPartitionedConvolver::new(
            &[0.0],
            &[0.0],
            crate::convolution::DEFAULT_PARTITION,
        )
        .unwrap();
        let mut run_old_reused = || {
            let started = std::time::Instant::now();
            for (direction, gains) in &routes {
                let pair = set
                    .directional_dry_compact(*direction, solver.layout(), *gains, amounts)
                    .unwrap();
                old_convolver.transition_to_pair(
                    &pair.0,
                    &pair.1,
                    crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
                );
            }
            started.elapsed()
        };
        let mut run_new_reused = || {
            let started = std::time::Instant::now();
            for (direction, gains) in &routes {
                let taps = set
                    .directional_prepared_taps(*direction, solver.layout(), *gains, amounts)
                    .unwrap()
                    .unwrap();
                new_convolver.transition_to_packed_time(
                    taps,
                    crate::convolution::DIRECTIONAL_FILTER_TRANSITION_SAMPLES,
                );
            }
            started.elapsed()
        };
        let mut old_reused_samples = Vec::new();
        let mut new_reused_samples = Vec::new();
        for round in 0..4 {
            if round % 2 == 0 {
                old_reused_samples.push(run_old_reused());
                new_reused_samples.push(run_new_reused());
            } else {
                new_reused_samples.push(run_new_reused());
                old_reused_samples.push(run_old_reused());
            }
        }
        old_reused_samples.sort();
        new_reused_samples.sort();
        let old_reused = old_reused_samples[old_reused_samples.len() / 2];
        let new_reused = new_reused_samples[new_reused_samples.len() / 2];
        println!(
            "moving filter prep (4000 directions, ABBA median of 4): old {:.3} us, new {:.3} us, speedup {:.2}x; synchronous retarget old {:.3} us, new {:.3} us, speedup {:.2}x",
            old.as_secs_f64() * 1e6 / routes.len() as f64,
            new.as_secs_f64() * 1e6 / routes.len() as f64,
            old.as_secs_f64() / new.as_secs_f64(),
            old_reused.as_secs_f64() * 1e6 / routes.len() as f64,
            new_reused.as_secs_f64() * 1e6 / routes.len() as f64,
            old_reused.as_secs_f64() / new_reused.as_secs_f64(),
        );
    }
}

#[cfg(test)]
mod front_ear_integration_tests {
    use super::*;
    #[test]
    fn policy_survives_snapshot_and_covers_bed_and_object_kernels() {
        let mut set = NativeHrtfSet::synthetic(12, 256, 512).unwrap();
        let solver = crate::vbap::VbapSolver::new();
        let direction = crate::directional::Direction {
            perceptual_width: false,
            position: [-1., 1., 0.],
            head: None,
            diffuse: 0.,
            horizontal_only: false,
            width: 0.,
            height: 0.,
            depth: 0.,
        };
        let mut gains = [0.; crate::vbap::MAX_BUS_COUNT];
        gains[0] = 1.;
        let amounts = [0.; crate::vbap::MAX_BUS_COUNT];
        let dry = set
            .directional_dry_compact(direction, solver.layout(), gains, amounts)
            .unwrap();
        let bed = set
            .mixed_speaker("FrontLeft", solver.layout().as_str(), 45., 0., 0.)
            .unwrap();
        set.front_ear_isolation = true;
        let snapshot = set.preparation_snapshot();
        assert!(snapshot.front_ear_isolation);
        let changed = snapshot
            .directional_dry_compact(direction, solver.layout(), gains, amounts)
            .unwrap();
        assert_eq!(changed.0, dry.0);
        assert!(changed.1.iter().all(|v| *v == 0.));
        let changed = set
            .mixed_speaker("FrontLeft", solver.layout().as_str(), 45., 0., 0.)
            .unwrap();
        assert_eq!(changed.0, bed.0);
        assert!(changed.1.iter().all(|v| *v == 0.));
    }
}

#[cfg(test)]
mod measured_response_tests {
    use super::*;
    fn manifest() -> std::path::PathBuf {
        std::env::var_os("SDA_SHARED_PROFILE_MANIFEST")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")
            })
    }
    #[test]
    fn shared_hrtfhq_lower_speaker_fallback_retains_the_selected_lower_field() {
        let set = NativeHrtfSet::load_calibrated(&manifest()).unwrap();
        let companion = set.speaker_set.as_ref().unwrap();
        let mut checked = 0;
        for layout in [
            crate::vbap::LayoutId::Sony360Ra13,
            crate::vbap::LayoutId::Itu22_2,
        ] {
            for speaker in crate::vbap::speakers(layout)
                .iter()
                .filter(|s| s.elevation < 0.0)
            {
                let azimuth = f64::from(speaker.azimuth);
                let elevation = f64::from(speaker.elevation);
                if set.has_exact_measurement(azimuth, elevation)
                    || companion.has_exact_measurement(azimuth, elevation)
                {
                    continue;
                }
                let actual = set.speaker_ir(azimuth, elevation).unwrap();
                assert_eq!(
                    actual.elevation, elevation,
                    "{} lost its lower elevation",
                    speaker.name
                );
                let (left, right) = set
                    .directional_grid
                    .interpolate(&set.cache, azimuth, elevation);
                assert_eq!(actual.dry, [left, right].concat());
                assert!(actual.dry.iter().all(|v| v.is_finite()));
                assert!(actual.dry.iter().any(|v| v.abs() > 1e-6));
                assert_ne!(
                    actual.dry,
                    companion.nearest(azimuth, elevation).unwrap().dry
                );
                let mut expected = set
                    .directional_grid
                    .interpolate(&set.cache, azimuth, elevation);
                expected.0.resize(set.speaker_filter_len(), 0.0);
                expected.1.resize(set.speaker_filter_len(), 0.0);
                assert_eq!(
                    set.mixed_speaker(speaker.name, layout.as_str(), azimuth, elevation, 0.0)
                        .unwrap(),
                    expected
                );
                checked += 1;
            }
        }
        assert!(
            checked >= 4,
            "both layouts must exercise missing lower speaker anchors"
        );
        // The accepted upper-speaker response remains on its existing fallback.
        assert_eq!(
            set.speaker_ir(135.0, 35.0).unwrap().dry,
            companion.nearest(135.0, 35.0).unwrap().dry
        );
    }

    #[test]
    fn shared_hrtfhq_per_source_mode_selects_local_filters_for_all_7_1_4_speakers() {
        let base = NativeHrtfSet::load_calibrated(&manifest()).unwrap();
        assert_eq!(base.subject_id.as_deref(), Some("apple-public-hrtfhq"));
        assert_eq!(base.simulation_shape().0, 542);
        let mut global = base.clone();
        let mut per_source = base;
        global.set_diffuse_field_mode(true, false).unwrap();
        per_source.set_diffuse_field_mode(true, true).unwrap();

        assert_eq!(
            per_source.active_diffuse_field_selection(),
            DiffuseFieldSelection::PerSource
        );
        let companion = per_source.speaker_set.as_deref().unwrap();
        assert_eq!(
            companion.active_diffuse_field_selection(),
            DiffuseFieldSelection::PerSource
        );

        let mut locally_changed = 0;
        let mut companion_only = 0;
        let mut companion_locally_changed = 0;
        for speaker in crate::vbap::speakers(crate::vbap::LayoutId::Dolby7_1_4) {
            let azimuth = f64::from(speaker.azimuth);
            let elevation = f64::from(speaker.elevation);
            let uses_companion = !per_source.has_exact_measurement(azimuth, elevation)
                && companion.has_exact_measurement(azimuth, elevation);
            let global_pair = global
                .mixed_speaker(
                    speaker.name,
                    "7.1.4",
                    azimuth,
                    elevation,
                    0.0,
                )
                .unwrap();
            let local_pair = per_source
                .mixed_speaker(
                    speaker.name,
                    "7.1.4",
                    azimuth,
                    elevation,
                    0.0,
                )
                .unwrap();
            let difference = global_pair
                .0
                .iter()
                .chain(&global_pair.1)
                .zip(local_pair.0.iter().chain(&local_pair.1))
                .map(|(global, local)| (global - local).abs())
                .fold(0.0_f32, f32::max);
            let changed = difference > 1.0e-6;
            locally_changed += usize::from(changed);
            if uses_companion {
                companion_only += 1;
                companion_locally_changed += usize::from(changed);
            }
        }
        assert_eq!(companion_only, 4, "all four overhead anchors use companion data");
        assert!(
            locally_changed > 0,
            "HRTFHQ PerSource selected but no 7.1.4 speaker filter differs from Global"
        );
        assert!(
            companion_locally_changed > 0,
            "sparse companion speakers did not receive projected dense local filters"
        );
    }

    #[test]
    fn shared_hrtfhq_preserves_every_measured_anchor_and_its_matching_fallback() {
        let mut set = NativeHrtfSet::load_without_shared_clarity(&manifest()).unwrap();
        assert_eq!(set.positions.len(), 542);
        assert_eq!(set.subject_id.as_deref(), Some("apple-public-hrtfhq"));
        let fallback = set.speaker_set.as_ref().unwrap();
        assert_eq!(fallback.positions.len(), 17);
        assert_eq!(fallback.subject_id, set.subject_id);
        for (position, ir) in set.positions.iter().zip(set.cache.iter()) {
            let pair =
                set.directional_grid
                    .interpolate(&set.cache, position.azimuth, position.elevation);
            let n = ir.dry.len() / 2;
            for (ear, actual) in [&pair.0, &pair.1].into_iter().enumerate() {
                for (i, &sample) in actual.iter().enumerate() {
                    let expected = if i < n { ir.dry[ear * n + i] } else { 0.0 };
                    assert!(
                        (sample - expected).abs() < 1e-6,
                        "changed measured response at {}/{}, ear{ear}",
                        position.azimuth,
                        position.elevation
                    );
                }
            }
        }
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            set.configure_spatial_cues(layout).unwrap();
            assert!(set.spatial_cues_active());
        }
    }
    #[test]
    fn shared_hrtfhq_rejects_old_processing_on_the_new_measurements() {
        let original: serde_json::Value =
            serde_json::from_slice(&read(manifest()).unwrap()).unwrap();
        let root = std::env::temp_dir().join(format!("sda-measured-policy-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("hrtf-set.json");
        for flag in [
            "historicalInterpolation",
            "frontEarIsolation",
            "spatialCues",
            "mobileDirectOnly",
        ] {
            let mut bad = original.clone();
            bad["processing"][flag] = true.into();
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            let error = NativeHrtfSet::load_calibrated(&path).err().unwrap();
            assert!(
                error.contains("Measured response profile"),
                "{flag}: {error}"
            );
        }
        let mut bad = original;
        bad["measuredResponseVersion"] = 99.into();
        std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(NativeHrtfSet::load_calibrated(&path).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn shared_hrtfhq_interpolation_does_not_jump_at_equal_weight_directions() {
        let set = NativeHrtfSet::load_calibrated(&manifest()).unwrap();
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let position = crate::spatial::head_relative_adm([-0.8, -0.5, 0.8], Some([q, 0.0, 0.0, q]));
        let direction = crate::spatial::adm_to_spherical(position);
        let el = f64::from(direction.elevation);
        for az in [45.0, -45.0, 135.0, -135.0] {
            let a = set
                .directional_grid
                .interpolate(&set.cache, az - 0.000001, el);
            let b = set
                .directional_grid
                .interpolate(&set.cache, az + 0.000001, el);
            let energy: f64 = a.0.iter().chain(&a.1).map(|&x| f64::from(x).powi(2)).sum();
            let error: f64 =
                a.0.iter()
                    .chain(&a.1)
                    .zip(b.0.iter().chain(&b.1))
                    .map(|(&a, &b)| f64::from(a - b).powi(2))
                    .sum();
            assert!(
                (error / energy).sqrt() < 0.0001,
                "waveform jumps across equal weights {az}/{el}: {}",
                (error / energy).sqrt()
            );
        }
    }
    #[test]
    fn shared_hrtfhq_head_pose_retains_measured_ear_timing() {
        let set = NativeHrtfSet::load_calibrated(&manifest()).unwrap();
        let q = std::f32::consts::FRAC_1_SQRT_2;
        let direction = crate::directional::Direction {
            perceptual_width: false,
            position: [0.0, 1.0, 0.0],
            head: Some([0.0, 0.0, q, q]),
            width: 0.0,
            height: 0.0,
            depth: 0.0,
            diffuse: 0.0,
            horizontal_only: false,
        };
        let actual = set.directional_grid.footprint(&set.cache, direction);
        let expected = set.directional_grid.interpolate(&set.cache, -90.0, 0.0);
        let front = set.directional_grid.interpolate(&set.cache, 0.0, 0.0);
        let error = actual
            .0
            .iter()
            .chain(&actual.1)
            .zip(expected.0.iter().chain(&expected.1))
            .map(|(a, b)| (*a - *b).abs())
            .fold(0.0f32, f32::max);
        assert!(error < 1e-5);
        assert!(
            actual
                .0
                .iter()
                .zip(&front.0)
                .any(|(a, b)| (*a - *b).abs() > 0.01)
        );
    }
}

#[cfg(test)]
mod continuous_diffuse_reference_tests {
    use super::*;
    fn set() -> NativeHrtfSet {
        NativeHrtfSet::load_calibrated(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json"),
        )
        .unwrap()
    }
    #[test]
    fn diffuse_reference_preserves_measured_anchor_levels() {
        let set = set();
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            let solver = crate::vbap::VbapSolver::with_layout(layout);
            let basis: Vec<_> = crate::vbap::speakers(layout)
                .iter()
                .map(|s| set.nearest(s.azimuth as f64, s.elevation as f64).unwrap())
                .collect();
            for horizontal in [false, true] {
                for ir in set.cache.iter() {
                    let (a, e) = (ir.azimuth.to_radians(), ir.elevation.to_radians());
                    let p = if ir.elevation.abs() == 90. {
                        [0., 0., ir.elevation.signum() as f32]
                    } else {
                        [
                            (-a.sin() * e.cos()) as f32,
                            (a.cos() * e.cos()) as f32,
                            e.sin() as f32,
                        ]
                    };
                    let gains = if horizontal {
                        solver.pan_horizontal(p, 0.)
                    } else {
                        solver.pan(p, 0.)
                    };
                    let norm = gains.iter().map(|g| g * g).sum::<f32>().sqrt();
                    if norm < 1e-8 {
                        let pair = set
                            .directional_dry_compact(
                                crate::directional::Direction {
                                    perceptual_width: false,
                                    position: p,
                                    head: None,
                                    width: 0.,
                                    height: 0.,
                                    depth: 0.,
                                    diffuse: 0.35,
                                    horizontal_only: horizontal,
                                },
                                layout,
                                gains,
                                [0.; crate::vbap::MAX_BUS_COUNT],
                            )
                            .unwrap();
                        assert!(pair.0.iter().chain(&pair.1).all(|v| *v == 0.));
                        continue;
                    }
                    let mut legacy =
                        vec![0.0f32; set.cache.iter().map(|ir| ir.dry.len()).max().unwrap()];
                    for (g, basis) in gains.iter().zip(&basis) {
                        for (v, ir) in legacy.iter_mut().zip(&basis.dry) {
                            *v += ir * g / norm;
                        }
                    }
                    let expected = legacy.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
                    let got = set
                        .diffuse_reference(
                            crate::directional::Direction {
                                perceptual_width: false,
                                position: p,
                                head: None,
                                width: 0.,
                                height: 0.,
                                depth: 0.,
                                diffuse: 0.35,
                                horizontal_only: horizontal,
                            },
                            layout,
                        )
                        .unwrap();
                    assert!(
                        (got / expected - 1.).abs() < 2e-5,
                        "anchor calibration changed: {} az={} el={} expected={expected} got={got}",
                        layout.as_str(),
                        ir.azimuth,
                        ir.elevation
                    );
                }
            }
        }
    }
    #[test]
    fn horizontal_diffuse_reference_keeps_level_near_vertical_rays() {
        let set = set();
        for layout in [
            crate::vbap::LayoutId::Dolby7_1_4,
            crate::vbap::LayoutId::Sony360Ra13,
        ] {
            for azimuth in [20.0f64, 40., 70., 110., 150.] {
                let a = azimuth.to_radians();
                let make = |elevation: f64| {
                    let e = elevation.to_radians();
                    crate::directional::Direction {
                        perceptual_width: false,
                        position: [
                            (-a.sin() * e.cos()) as f32,
                            (a.cos() * e.cos()) as f32,
                            e.sin() as f32,
                        ],
                        head: None,
                        width: 0.,
                        height: 0.,
                        depth: 0.,
                        diffuse: 0.35,
                        horizontal_only: true,
                    }
                };
                let expected = set.diffuse_reference(make(0.), layout).unwrap();
                for elevation in [-89.99, -80., -40., 40., 80., 89.99] {
                    let actual = set.diffuse_reference(make(elevation), layout).unwrap();
                    assert!(
                        (actual / expected - 1.).abs() < 2e-5,
                        "horizontal reference sag: {} az={azimuth} el={elevation} actual={actual} expected={expected}",
                        layout.as_str()
                    );
                }
            }
        }
    }

    #[test]
    fn diffuse_manual_level_is_applied_once_and_mute_stays_silent() {
        let set = set();
        let layout = crate::vbap::LayoutId::Dolby7_1_4;
        let solver = crate::vbap::VbapSolver::with_layout(layout);
        let p = [0.3, 0.7, 0.6];
        let gains = solver.pan(p, 0.);
        let d = crate::directional::Direction {
            perceptual_width: false,
            position: p,
            head: None,
            width: 20.,
            height: 30.,
            depth: 0.,
            diffuse: 0.35,
            horizontal_only: false,
        };
        let render = |g| {
            set.directional_dry_compact(d, layout, g, [0.; crate::vbap::MAX_BUS_COUNT])
                .unwrap()
        };
        let a = render(gains);
        let b = render(gains.map(|g| g * 0.5));
        let silence = render([0.; crate::vbap::MAX_BUS_COUNT]);
        for (x, y) in a.0.iter().chain(&a.1).zip(b.0.iter().chain(&b.1)) {
            assert!((x * 0.5 - y).abs() < 1e-6);
        }
        assert!(silence.0.iter().chain(&silence.1).all(|v| *v == 0.));
    }
    #[test]
    fn diffuse_reference_is_shared_safely_by_cold_preparation_snapshots() {
        let set = set().preparation_snapshot();
        let mut workers = Vec::new();
        for _ in 0..4 {
            let set = set.clone();
            workers.push(std::thread::spawn(move || {
                set.diffuse_reference(
                    crate::directional::Direction {
                        perceptual_width: false,
                        position: [0., 0., 1.],
                        head: None,
                        width: 0.,
                        height: 0.,
                        depth: 0.,
                        diffuse: 0.35,
                        horizontal_only: false,
                    },
                    crate::vbap::LayoutId::Dolby7_1_4,
                )
                .unwrap()
            }));
        }
        let result: Vec<_> = workers.into_iter().map(|w| w.join().unwrap()).collect();
        assert!(result.iter().all(|v| v.to_bits() == result[0].to_bits()));
    }
}
