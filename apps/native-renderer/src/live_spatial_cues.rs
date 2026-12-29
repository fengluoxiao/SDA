//! Prepared off the render worker; apply without clearing source histories or FIFO.
use crate::{Engine, bus_renderer::BusRenderer, direct_renderer, hrtf::NativeHrtfSet, vbap};
pub struct PreparedCueUpdate {
    set: NativeHrtfSet,
    bus: BusRenderer,
    layout: vbap::LayoutId,
    wet: f32,
    reference_update: bool,
    per_source_diffuse_field: bool,
}
impl PreparedCueUpdate {
    pub fn reference_monitor_id(&self) -> Option<&'static str> {
        self.reference_update.then(|| {
            if self
                .set
                .room_profile
                .as_deref()
                .is_some_and(crate::reference_room::is_profile)
            {
                crate::reference_room::ID
            } else {
                ""
            }
        })
    }
    /// Prepare the complete optional listening room before the render-worker
    /// handoff. Both enabling and returning to standard use one transaction.
    pub fn load_reference(path: &str, layout: &str, id: &str, gain: f32) -> Result<Self, String> {
        Self::load_reference_with_diffuse_field(path, layout, id, gain, false)
    }

    /// Prepare a reference-monitor update with the same diffuse-field bank
    /// selection as the active listening profile. Selecting the bank here is
    /// essential: the render worker must receive a complete replacement graph
    /// and cannot design or rebuild it on the audio thread.
    pub fn load_reference_with_diffuse_field(
        path: &str,
        layout: &str,
        id: &str,
        gain: f32,
        diffuse_field_tuning: bool,
    ) -> Result<Self, String> {
        Self::load_reference_with_diffuse_field_mode(
            path,
            layout,
            id,
            gain,
            diffuse_field_tuning,
            false,
        )
    }

    pub fn load_reference_with_diffuse_field_mode(
        path: &str,
        layout: &str,
        id: &str,
        gain: f32,
        diffuse_field_tuning: bool,
        per_source_diffuse_field: bool,
    ) -> Result<Self, String> {
        if !id.is_empty() && id != crate::reference_room::ID {
            return Err("Unknown reference monitor".into());
        }
        let layout = vbap::LayoutId::parse(layout).ok_or("unknown layout")?;
        let mut set = NativeHrtfSet::load_calibrated(std::path::Path::new(path))?;
        if !id.is_empty() && !set.uses_shared_measured_response() {
            return Err("Reference monitor requires the shared HRTF profile".into());
        }
        let per_source_diffuse_field = diffuse_field_tuning && per_source_diffuse_field;
        set.set_diffuse_field_mode(diffuse_field_tuning, per_source_diffuse_field)?;
        set.set_spatial_cue_gain(gain)?;
        let profile = if id.is_empty() {
            None
        } else {
            Some(crate::reference_room::profile(layout, gain / 0.5011872)?)
        };
        let settings = crate::cinema::Settings {
            enabled: profile.is_some(),
            ..Default::default()
        };
        set.configure_cinema(settings, profile);
        set.reserve_speaker_taps(crate::reference_room::FILTER_CAPACITY);
        set.configure_spatial_cues(layout)?;
        let wet = if id.is_empty() {
            set.effective_wet(0.0)
        } else {
            0.04
        };
        let solver = vbap::VbapSolver::with_layout(layout);
        let bus = BusRenderer::new(&set, &solver, wet)?;
        direct_renderer::warm_banks(&mut set, &solver, wet)?;
        Ok(Self {
            set,
            bus,
            layout,
            wet,
            reference_update: true,
            per_source_diffuse_field,
        })
    }

    pub fn load(path: &str, layout: &str, gain: f32) -> Result<Self, String> {
        Self::load_with_diffuse_field(path, layout, gain, false)
    }

    /// Prepare a spatial-cue update with the active diffuse-field selection
    /// already applied to the replacement HRTF bank and convolution graph.
    pub fn load_with_diffuse_field(
        path: &str,
        layout: &str,
        gain: f32,
        diffuse_field_tuning: bool,
    ) -> Result<Self, String> {
        Self::load_with_diffuse_field_mode(
            path,
            layout,
            gain,
            diffuse_field_tuning,
            false,
        )
    }

    pub fn load_with_diffuse_field_mode(
        path: &str,
        layout: &str,
        gain: f32,
        diffuse_field_tuning: bool,
        per_source_diffuse_field: bool,
    ) -> Result<Self, String> {
        let layout = vbap::LayoutId::parse(layout).ok_or("unknown layout")?;
        let mut set = NativeHrtfSet::load_calibrated(std::path::Path::new(path))?;
        let per_source_diffuse_field = diffuse_field_tuning && per_source_diffuse_field;
        set.set_diffuse_field_mode(diffuse_field_tuning, per_source_diffuse_field)?;
        set.set_spatial_cue_gain(gain)?;
        if set.uses_shared_measured_response() {
            set.reserve_speaker_taps(crate::reference_room::FILTER_CAPACITY);
        }
        set.configure_spatial_cues(layout)?;
        let wet = set.effective_wet(0.0);
        let solver = vbap::VbapSolver::with_layout(layout);
        let bus = BusRenderer::new(&set, &solver, wet)?;
        direct_renderer::warm_banks(&mut set, &solver, wet)?;
        Ok(Self {
            set,
            bus,
            layout,
            wet,
            reference_update: false,
            per_source_diffuse_field,
        })
    }
}

/// Prepared replacements for every active source. Preparation may populate
/// caches on the candidate set, while applying this value performs only
/// infallible convolver and route updates.
pub(crate) struct PreparedSourceCueRefresh {
    direct: Option<direct_renderer::PreparedCueRefresh>,
    near_reference: Option<direct_renderer::PreparedCueRefresh>,
    continuous: Option<crate::directional::PreparedDiffuseFieldRefresh>,
}

impl PreparedSourceCueRefresh {
    pub(crate) fn prepare(
        source: &crate::Source,
        set: &mut NativeHrtfSet,
        solver: &vbap::VbapSolver,
        wet: f32,
    ) -> Result<Self, String> {
        let direct = source
            .direct
            .as_deref()
            .map(|direct| direct.prepare_cue_filters(set, solver, wet))
            .transpose()?
            .flatten();
        let near_reference = source
            .direct
            .as_deref()
            .and_then(|direct| direct.near_reference.as_deref())
            .map(|reference| reference.prepare_cue_filters(set, solver, 0.0))
            .transpose()?
            .flatten();
        let continuous = source
            .continuous
            .as_deref()
            .map(|continuous| continuous.prepare_diffuse_field_refresh(set))
            .transpose()?;
        Ok(Self {
            direct,
            near_reference,
            continuous,
        })
    }

    fn apply(self, source: &mut crate::Source, set: &NativeHrtfSet) {
        let Self {
            direct,
            near_reference,
            continuous,
        } = self;
        if let Some(current) = source.direct.as_deref_mut() {
            current.apply_prepared_cue_filters(direct);
            if let Some(reference) = current.near_reference.as_deref_mut() {
                reference.apply_prepared_cue_filters(near_reference);
            } else {
                debug_assert!(near_reference.is_none());
            }
        } else {
            debug_assert!(direct.is_none() && near_reference.is_none());
        }
        if let Some(current) = source.continuous.as_deref_mut() {
            if let Some(prepared) = continuous {
                current.apply_prepared_diffuse_field_refresh(prepared, set);
            }
        } else {
            debug_assert!(continuous.is_none());
        }
    }
}

impl Engine {
    pub(crate) fn prepare_source_cue_updates_with<F>(
        &self,
        set: &mut NativeHrtfSet,
        wet: f32,
        mut prepare: F,
    ) -> Result<Vec<(String, PreparedSourceCueRefresh)>, String>
    where
        F: FnMut(
            &crate::Source,
            &mut NativeHrtfSet,
            &vbap::VbapSolver,
            f32,
        ) -> Result<PreparedSourceCueRefresh, String>,
    {
        let mut prepared = Vec::with_capacity(self.sources.len());
        for (id, source) in &self.sources {
            prepared.push((
                id.clone(),
                prepare(source, set, &self.vbap, wet)?,
            ));
        }
        Ok(prepared)
    }

    pub(crate) fn prepare_source_cue_updates(
        &self,
        set: &mut NativeHrtfSet,
        wet: f32,
    ) -> Result<Vec<(String, PreparedSourceCueRefresh)>, String> {
        self.prepare_source_cue_updates_with(set, wet, PreparedSourceCueRefresh::prepare)
    }

    pub(crate) fn apply_prepared_source_cue_updates(
        &mut self,
        prepared: Vec<(String, PreparedSourceCueRefresh)>,
        set: &NativeHrtfSet,
    ) {
        for (id, prepared) in prepared {
            if let Some(source) = self.sources.get_mut(&id) {
                prepared.apply(source, set);
            } else {
                debug_assert!(false, "prepared source disappeared before commit");
            }
        }
    }

    fn apply_spatial_cue_update_with<F>(
        &mut self,
        mut update: PreparedCueUpdate,
        prepare: F,
    ) -> Result<(), String>
    where
        F: FnMut(
            &crate::Source,
            &mut NativeHrtfSet,
            &vbap::VbapSolver,
            f32,
        ) -> Result<PreparedSourceCueRefresh, String>,
    {
        if self.layout != update.layout {
            return Err("spatial cue layout changed; retry".into());
        }
        let expected = self.listening.settings();
        let expected_diffuse_field = expected.diffuse_field_tuning;
        if update.set.diffuse_field_enabled() != expected_diffuse_field {
            return Err("spatial cue diffuse-field setting changed; retry".into());
        }
        if update.per_source_diffuse_field != expected.per_source_diffuse_field
            || update.set.per_source_diffuse_field_enabled()
                != expected.per_source_diffuse_field
        {
            return Err("spatial cue per-source diffuse-field setting changed; retry".into());
        }
        if self.profile_monitor_active {
            // Preserve the imported monitor when an explicit HRTF/cue action
            // prepares new filters. The native transaction owns both states.
            let mut settings = update.set.cinema.clone();
            settings.monitor = self.cinema.monitor.clone();
            update
                .set
                .configure_cinema(settings, update.set.room_profile.clone());
            update.set.configure_spatial_cues(self.layout)?;
            update.bus =
                crate::bus_renderer::BusRenderer::new(&update.set, &self.vbap, update.wet)?;
        }
        let old = self.active_hrtf_set.as_ref().ok_or("HRTF not loaded")?;
        if old.simulation_shape() != update.set.simulation_shape()
            || (!update.reference_update
                && !update.set.uses_shared_measured_response()
                && old.speaker_filter_len() != update.set.speaker_filter_len())
        {
            return Err("spatial cue asset shape changed".into());
        }
        let prepared =
            self.prepare_source_cue_updates_with(&mut update.set, update.wet, prepare)?;
        // Every fallible operation is complete. The remaining state changes are
        // one native transaction and preserve all source/convolution history.
        self.apply_prepared_source_cue_updates(prepared, &update.set);
        // No graph replacement, transport operation, PCM flush, or clock reset.
        if let Some(bus) = self.bus_renderer.as_mut() {
            bus.transition_filters_from(&update.bus);
        }
        if update.reference_update {
            self.cinema = update.set.cinema.clone();
            self.room_profile = update.set.room_profile.clone();
            self.near_field.enabled = false;
            self.bed_compatibility = false;
            self.direct_objects = true;
            self.set_directional_hrtf(true);
        }
        self.publish_hrtf_set(update.set);
        self.hrtf_wet_weight = update.wet;
        Ok(())
    }

    pub fn apply_spatial_cue_update(
        &mut self,
        update: PreparedCueUpdate,
    ) -> Result<(), String> {
        self.apply_spatial_cue_update_with(update, PreparedSourceCueRefresh::prepare)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Source, convolution::DEFAULT_PARTITION as N};
    fn path() -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json")
            .to_str()
            .unwrap()
            .into()
    }
    #[test]
    fn live_cues_preserve_transport_sources_and_convolution_history() {
        for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
            let path = path();
            let mut initial = PreparedCueUpdate::load(&path, layout.as_str(), 0.5011872).unwrap();
            let mut target = PreparedCueUpdate::load(&path, layout.as_str(), 1.0).unwrap();
            let solver = vbap::VbapSolver::with_layout(layout);
            let gains = crate::bus_renderer::route(&solver, [0.6, 0.0, -0.8], None, 0.0);
            let mut direct = direct_renderer::DirectSource::new(&initial.set, initial.wet).unwrap();
            direct
                .update(&mut initial.set, &solver, initial.wet, gains)
                .unwrap();
            let mut reference =
                direct_renderer::DirectSource::new(&target.set, target.wet).unwrap();
            reference
                .update(&mut target.set, &solver, target.wet, gains)
                .unwrap();
            // Both convolvers receive identical history, with different cue filters.
            for block in 0..20 {
                for i in 0..N {
                    let v = ((block * N + i) as f32 * 0.037).sin() * 0.01;
                    direct.input[i] = v;
                    reference.input[i] = v;
                }
                direct.finish_block();
                reference.finish_block();
            }
            direct
                .refresh_cue_filters(&mut target.set, &solver, target.wet)
                .unwrap();
            for block in 20..24 {
                for i in 0..N {
                    let v = ((block * N + i) as f32 * 0.037).sin() * 0.01;
                    direct.input[i] = v;
                    reference.input[i] = v;
                }
                direct.finish_block();
                reference.finish_block();
                if block >= 22 {
                    for (a, b) in direct
                        .left
                        .iter()
                        .chain(&direct.right)
                        .zip(reference.left.iter().chain(&reference.right))
                    {
                        assert!((a - b).abs() < 1e-6, "history lost: {a} {b}");
                    }
                }
            }
            // Beds and continuous-object residuals also keep their convolution tails.
            for block in 0..24 {
                if block == 20 {
                    initial.bus.transition_filters_from(&target.bus);
                }
                initial.bus.begin_block();
                target.bus.begin_block();
                for i in 0..N {
                    let v = ((block * N + i) as f32 * 0.043).sin() * 0.01;
                    initial.bus.add(v, &gains, i);
                    target.bus.add(v, &gains, i);
                    initial.bus.add_reflections(v, &gains, i);
                    target.bus.add_reflections(v, &gains, i);
                }
                initial.bus.finish_block().unwrap();
                target.bus.finish_block().unwrap();
                if block >= 22 {
                    for i in 0..N {
                        let a = initial.bus.output_at(i);
                        let b = target.bus.output_at(i);
                        assert!(
                            (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6,
                            "bus history lost"
                        );
                    }
                }
            }
            let mut engine = Engine::new(48000, 2);
            engine.layout = layout;
            engine.vbap = solver;
            engine.active_hrtf_set = Some(initial.set);
            engine.bus_renderer = Some(initial.bus);
            engine.sample_pos = 12345;
            engine.render_epoch = 77;
            engine.paused = true;
            engine.output_gain = 0.72;
            engine.sources.insert("obj".into(), Source::default());
            let source = engine.sources.get_mut("obj").unwrap();
            source.direct = Some(Box::new(direct));
            source.samples.write(12345, 12345, &[0.3, -0.2]);
            for (index, db) in [0.0f32, -3.0, -6.0, -9.0, -12.0, -6.0]
                .into_iter()
                .enumerate()
            {
                engine.paused = index % 2 == 0;
                engine
                    .apply_spatial_cue_update(
                        PreparedCueUpdate::load(&path, layout.as_str(), 10.0f32.powf(db / 20.0))
                            .unwrap(),
                    )
                    .unwrap();
                assert_eq!(engine.sample_pos, 12345);
                assert_eq!(engine.render_epoch, 77);
                assert_eq!(engine.paused, index % 2 == 0);
                assert_eq!(engine.output_gain, 0.72);
                assert!(engine.sources["obj"].direct.is_some());
                assert!(engine.sources["obj"].samples.has_at(12345));
            }
        }
    }
    fn shared_path() -> String {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json")
            .to_str()
            .unwrap()
            .into()
    }
    #[test]
    fn reference_roundtrip_keeps_pcm_clock_pose_and_direct_object_filters() {
        for layout in [
            vbap::LayoutId::Dolby7_1_4,
            vbap::LayoutId::Sony360Ra13,
            vbap::LayoutId::parse("2.0").unwrap(),
        ] {
            let mut initial =
                PreparedCueUpdate::load(&shared_path(), layout.as_str(), 0.5011872).unwrap();
            let mut e = Engine::new(48000, 2);
            e.layout = layout;
            e.vbap = vbap::VbapSolver::with_layout(layout);
            let direction = crate::directional::Direction {
                perceptual_width: false,
                diffuse: 0.,
                horizontal_only: false,
                position: [0.4, 0.6, 0.7],
                head: None,
                width: 0.,
                height: 0.,
                depth: 0.,
            };
            let gains = crate::bus_renderer::route(&e.vbap, direction.position, None, 0.);
            let amounts = [0.; vbap::MAX_BUS_COUNT];
            let dry = initial
                .set
                .directional_dry_compact(direction, layout, gains, amounts)
                .unwrap();
            e.active_hrtf_set = Some(initial.set);
            e.bus_renderer = Some(initial.bus);
            e.set_direct_objects(true).unwrap();
            e.set_directional_hrtf(true);
            e.head_pose = Some([0., 0.258819, 0., 0.9659258]);
            e.sample_pos = 23456;
            e.render_epoch = 81;
            e.output_gain = 0.73;
            e.paused = false;
            let mut source = Source::default();
            source.samples.write(23456, 23456, &[0.02, -0.03, 0.04]);
            e.sources.insert("obj:1".into(), source);
            for id in [crate::reference_room::ID, "", crate::reference_room::ID, ""] {
                let prepared = PreparedCueUpdate::load_reference(
                    &shared_path(),
                    layout.as_str(),
                    id,
                    0.5011872,
                )
                .unwrap();
                assert_eq!(prepared.reference_monitor_id(), Some(id));
                assert_eq!(
                    dry,
                    prepared
                        .set
                        .directional_dry_compact(direction, layout, gains, amounts)
                        .unwrap()
                );
                e.apply_spatial_cue_update(prepared).unwrap();
                assert_eq!(e.sample_pos, 23456);
                assert_eq!(e.render_epoch, 81);
                assert!(!e.paused);
                assert_eq!(e.output_gain, 0.73);
                assert_eq!(e.head_pose, Some([0., 0.258819, 0., 0.9659258]));
                assert!(e.sources["obj:1"].samples.has_at(23456));
                assert!(e.direct_objects && e.directional_hrtf);
                assert_eq!(e.room_profile.is_some(), !id.is_empty());
                assert_eq!(e.cinema.enabled, !id.is_empty());
            }
            assert!(
                PreparedCueUpdate::load_reference(
                    &shared_path(),
                    layout.as_str(),
                    "not-a-room",
                    0.5011872
                )
                .is_err()
            );
            let other = if layout == vbap::LayoutId::Dolby7_1_4 {
                "360RA-13"
            } else {
                "7.1.4"
            };
            let stale = PreparedCueUpdate::load_reference(
                &shared_path(),
                other,
                crate::reference_room::ID,
                0.5011872,
            )
            .unwrap();
            assert!(e.apply_spatial_cue_update(stale).is_err());
            assert!(e.room_profile.is_none());
            assert_eq!(e.sample_pos, 23456);
            assert!(e.sources["obj:1"].samples.has_at(23456));
            e.bed_compatibility = true;
            e.direct_objects = false;
            e.set_directional_hrtf(false);
            e.apply_spatial_cue_update(
                PreparedCueUpdate::load_reference(
                    &shared_path(),
                    layout.as_str(),
                    crate::reference_room::ID,
                    0.5011872,
                )
                .unwrap(),
            )
            .unwrap();
            assert!(!e.bed_compatibility && e.direct_objects && e.directional_hrtf);
            for next in [vbap::LayoutId::parse(other).unwrap(), layout] {
                e.set_layout(next).unwrap();
                let profile = e.room_profile.as_ref().unwrap();
                assert_eq!(profile.layout, next.as_str());
                assert_eq!(profile.speakers.len(), vbap::speakers(next).len());
                assert_eq!(e.sample_pos, 23456);
                assert_eq!(e.render_epoch, 81);
                assert!(e.sources["obj:1"].samples.has_at(23456));
            }
        }
    }
    #[test]
    fn reference_bed_and_object_residual_filters_are_nonzero_and_stereo_calibration_survives() {
        let standard =
            PreparedCueUpdate::load_reference(&shared_path(), "7.1.4", "", 0.5011872).unwrap();
        let reference = PreparedCueUpdate::load_reference(
            &shared_path(),
            "7.1.4",
            crate::reference_room::ID,
            0.5011872,
        )
        .unwrap();
        let solver = vbap::VbapSolver::with_layout(vbap::LayoutId::Dolby7_1_4);
        assert!(
            crate::stereo_bass::prepare(&reference.set, &solver, reference.wet)
                .unwrap()
                .is_some()
        );
        for sp in vbap::speakers(solver.layout()) {
            let (dl, dr) = reference
                .set
                .mixed_speaker(sp.name, "7.1.4", sp.azimuth as f64, sp.elevation as f64, 0.)
                .unwrap();
            let (rl, rr) = reference
                .set
                .mixed_speaker(
                    sp.name,
                    "7.1.4",
                    sp.azimuth as f64,
                    sp.elevation as f64,
                    reference.wet,
                )
                .unwrap();
            let (sl, sr) = standard
                .set
                .mixed_speaker(sp.name, "7.1.4", sp.azimuth as f64, sp.elevation as f64, 0.)
                .unwrap();
            assert_eq!(dl, sl);
            assert_eq!(dr, sr);
            let difference = rl
                .iter()
                .chain(&rr)
                .zip(dl.iter().chain(&dr))
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(
                difference > 1e-7,
                "no reference contribution for {}",
                sp.name
            );
        }
    }
    #[test]
    fn reference_roundtrip_accepts_the_shared_seventeen_direction_speaker_bank() {
        let bank = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json");
        let initial =
            PreparedCueUpdate::load_reference(bank.to_str().unwrap(), "7.1.4", "", 0.5011872)
                .unwrap();
        assert_eq!(initial.set.simulation_shape().0, 17);
        let mut engine = Engine::new(48000, 2);
        engine.active_hrtf_set = Some(initial.set);
        engine.bus_renderer = Some(initial.bus);
        engine.sample_pos = 9876;
        engine.render_epoch = 42;
        for id in [crate::reference_room::ID, ""] {
            engine
                .apply_spatial_cue_update(
                    PreparedCueUpdate::load_reference(
                        bank.to_str().unwrap(),
                        "7.1.4",
                        id,
                        0.5011872,
                    )
                    .unwrap(),
                )
                .unwrap();
            assert_eq!(
                engine
                    .active_hrtf_set
                    .as_ref()
                    .unwrap()
                    .simulation_shape()
                    .0,
                17
            );
            assert_eq!(engine.sample_pos, 9876);
            assert_eq!(engine.render_epoch, 42);
            assert_eq!(engine.room_profile.is_some(), !id.is_empty());
        }
    }
    #[test]
    fn live_cues_reject_invalid_gain() {
        for gain in [0.0, -1.0, 2.0, f32::NAN, f32::INFINITY] {
            assert!(PreparedCueUpdate::load(&path(), "7.1.4", gain).is_err());
        }
    }
    fn synthetic_update_with_mode(
        layout: vbap::LayoutId,
        gain: f32,
        per_source_diffuse_field: bool,
    ) -> PreparedCueUpdate {
        let mut set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        set.set_diffuse_field_mode(true, per_source_diffuse_field).unwrap();
        set.set_spatial_cue_gain(gain).unwrap();
        set.configure_spatial_cues(layout).unwrap();
        let wet = set.effective_wet(0.0);
        let solver = vbap::VbapSolver::with_layout(layout);
        let bus = BusRenderer::new(&set, &solver, wet).unwrap();
        PreparedCueUpdate {
            set,
            bus,
            layout,
            wet,
            reference_update: false,
            per_source_diffuse_field,
        }
    }
    fn synthetic_update(layout: vbap::LayoutId, gain: f32) -> PreparedCueUpdate {
        synthetic_update_with_mode(layout, gain, false)
    }
    #[test]
    fn spatial_cue_publication_keeps_prepared_diffuse_field_bank_and_clears_legacy_curves() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(layout).unwrap();
        engine
            .replace_hrtf(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.0)
            .unwrap();
        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        let source = Source {
            kind: crate::SourceKind::Bed,
            bed_label: Some("FrontLeft".into()),
            ..Default::default()
        };
        engine.sources.insert("bed:left".into(), source);
        engine.route_source_now("bed:left", 0).unwrap();
        engine
            .apply_spatial_cue_update(synthetic_update(layout, 1.0))
            .unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        assert_eq!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_provenance(),
            crate::diffuse_field::Provenance::NotEqualized
        );
    }

    fn engine_with_diffuse_field(path: &str, layout: vbap::LayoutId) -> Engine {
        let set = NativeHrtfSet::load_calibrated(std::path::Path::new(path)).unwrap();
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(layout).unwrap();
        engine.replace_hrtf(set, 0.0).unwrap();
        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        engine
    }

    #[test]
    fn production_residual_bank_loader_preserves_diffuse_field_across_live_updates() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let mut engine = engine_with_diffuse_field(&shared_path(), layout);
        let shape = engine.active_hrtf_set.as_ref().unwrap().simulation_shape();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_filter()
                .is_some()
        );

        let update =
            PreparedCueUpdate::load_with_diffuse_field(&shared_path(), layout.as_str(), 1.0, true)
                .unwrap();
        assert!(update.set.diffuse_field_enabled());
        engine.apply_spatial_cue_update(update).unwrap();
        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert!(active.diffuse_field_enabled());
        assert!(active.diffuse_field_filter().is_some());
        assert_eq!(
            active.diffuse_field_provenance(),
            crate::diffuse_field::Provenance::Unverified
        );
        assert_eq!(active.simulation_shape(), shape);

        for id in ["", crate::reference_room::ID] {
            let update = PreparedCueUpdate::load_reference_with_diffuse_field(
                &shared_path(),
                layout.as_str(),
                id,
                0.5011872,
                true,
            )
            .unwrap();
            engine.apply_spatial_cue_update(update).unwrap();
            let active = engine.active_hrtf_set.as_ref().unwrap();
            assert!(active.diffuse_field_enabled());
            assert_eq!(
                active.diffuse_field_provenance(),
                crate::diffuse_field::Provenance::Unverified
            );
            assert_eq!(engine.room_profile.is_some(), !id.is_empty());
        }
    }

    #[test]
    fn production_publisher_equalized_loader_keeps_identity_bank_selected() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let sadie_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../mobile/assets/hrtf-mobile-direct/hrtf-set.json");
        let mut engine = engine_with_diffuse_field(sadie_path.to_str().unwrap(), layout);
        let initial = engine.active_hrtf_set.as_ref().unwrap();
        assert!(initial.diffuse_field_enabled());
        assert!(initial.diffuse_field_filter().is_none());
        assert_eq!(
            initial.diffuse_field_provenance(),
            crate::diffuse_field::Provenance::PublisherEqualized
        );

        let update = PreparedCueUpdate::load_with_diffuse_field(
            sadie_path.to_str().unwrap(),
            layout.as_str(),
            1.0,
            true,
        )
        .unwrap();
        let expected_preparation = update.set.preparation_id();
        assert!(update.set.diffuse_field_enabled());
        assert!(update.set.diffuse_field_filter().is_none());
        engine.apply_spatial_cue_update(update).unwrap();
        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert!(active.diffuse_field_enabled());
        assert_eq!(active.preparation_id(), expected_preparation);
        assert!(active.diffuse_field_filter().is_none());
        assert_eq!(
            active.diffuse_field_provenance(),
            crate::diffuse_field::Provenance::PublisherEqualized
        );
    }

    #[test]
    fn stale_raw_cue_update_is_rejected_when_diffuse_field_is_enabled() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let mut engine = engine_with_diffuse_field(&shared_path(), layout);
        let stale = PreparedCueUpdate::load(&shared_path(), layout.as_str(), 1.0).unwrap();
        assert!(!stale.set.diffuse_field_enabled());
        let error = engine.apply_spatial_cue_update(stale).unwrap_err();
        assert!(
            error.contains("diffuse-field setting changed"),
            "unexpected error: {error}"
        );
        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert!(active.diffuse_field_enabled());
        assert!(active.diffuse_field_filter().is_some());
    }

    #[test]
    fn stale_global_cue_update_is_rejected_when_per_source_diffuse_field_is_enabled() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(layout).unwrap();
        engine
            .replace_hrtf(NativeHrtfSet::synthetic(24, 96, 768).unwrap(), 0.0)
            .unwrap();
        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                per_source_diffuse_field: true,
                ..Default::default()
            })
            .unwrap();

        let accepted = synthetic_update_with_mode(layout, 1.0, true);
        assert!(accepted.set.per_source_diffuse_field_enabled());
        engine.apply_spatial_cue_update(accepted).unwrap();
        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert!(active.diffuse_field_enabled());
        assert!(active.per_source_diffuse_field_enabled());

        let stale = synthetic_update_with_mode(layout, 1.0, false);
        let error = engine.apply_spatial_cue_update(stale).unwrap_err();
        assert!(
            error.contains("per-source diffuse-field setting changed"),
            "unexpected error: {error}"
        );
        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert!(active.diffuse_field_enabled());
        assert!(active.per_source_diffuse_field_enabled());
    }

    fn direct_source_fixture(
        set: &mut NativeHrtfSet,
        layout: vbap::LayoutId,
        position: [f32; 3],
        wet: f32,
    ) -> direct_renderer::DirectSource {
        let solver = vbap::VbapSolver::with_layout(layout);
        let gains = crate::bus_renderer::route(&solver, position, None, 0.0);
        let mut source = direct_renderer::DirectSource::new(set, wet).unwrap();
        source.update(set, &solver, wet, gains).unwrap();
        source
    }

    fn continuous_source_fixture(
        set: &mut NativeHrtfSet,
        layout: vbap::LayoutId,
        position: [f32; 3],
    ) -> crate::directional::ContinuousSource {
        let solver = vbap::VbapSolver::with_layout(layout);
        let direction = crate::directional::Direction {
            perceptual_width: false,
            diffuse: 0.0,
            horizontal_only: false,
            position,
            head: None,
            width: 0.0,
            height: 0.0,
            depth: 0.0,
        };
        let gains = crate::bus_renderer::route(&solver, position, None, 0.0);
        let mut source = crate::directional::ContinuousSource::new(set).unwrap();
        source.schedule(
            direction,
            layout,
            gains,
            [0.0; vbap::MAX_BUS_COUNT],
        );
        source.finish_pending_for_test(set).unwrap();
        source
    }

    #[test]
    fn cue_transaction_failure_is_atomic_and_retry_refreshes_every_source_path() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let positions = [[-0.6, 0.7, 0.2], [0.7, -0.5, 0.3]];
        let mut initial_set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        initial_set.set_diffuse_field_enabled(true).unwrap();
        initial_set.configure_spatial_cues(layout).unwrap();
        let initial_preparation = initial_set.preparation_id();
        let solver = vbap::VbapSolver::with_layout(layout);
        let initial_bus = BusRenderer::new(&initial_set, &solver, 0.0).unwrap();

        let mut engine = Engine::new(48_000, 2);
        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        engine.layout = layout;
        engine.vbap = solver;
        engine.active_hrtf_set = Some(initial_set.clone());
        engine.bus_renderer = Some(initial_bus);
        engine.sample_pos = 91_337;
        engine.render_epoch = 211;

        let mut baselines = Vec::new();
        for (index, position) in positions.into_iter().enumerate() {
            let mut source = Source {
                kind: crate::SourceKind::Object,
                position,
                ..Default::default()
            };
            let direct = direct_source_fixture(&mut initial_set, layout, position, 0.0);
            let near_reference = direct_source_fixture(&mut initial_set, layout, position, 0.0);
            let continuous = continuous_source_fixture(&mut initial_set, layout, position);
            source.direct = Some(Box::new(direct));
            source.direct.as_mut().unwrap().near_reference = Some(Box::new(near_reference));
            source.continuous = Some(Box::new(continuous));
            engine.sources.insert(format!("obj:{index}"), source);

            baselines.push((
                direct_source_fixture(&mut initial_set, layout, position, 0.0),
                direct_source_fixture(&mut initial_set, layout, position, 0.0),
                continuous_source_fixture(&mut initial_set, layout, position),
            ));
        }

        let update = synthetic_update(layout, 0.5);
        let mut attempts = 0;
        let error = engine
            .apply_spatial_cue_update_with(update, |source, set, solver, wet| {
                attempts += 1;
                if attempts == 2 {
                    Err("injected second-source preparation failure".into())
                } else {
                    PreparedSourceCueRefresh::prepare(source, set, solver, wet)
                }
            })
            .unwrap_err();
        assert!(error.contains("injected second-source"), "unexpected error: {error}");
        assert_eq!(attempts, 2);

        let active = engine.active_hrtf_set.as_ref().unwrap();
        assert_eq!(active.preparation_id(), initial_preparation);
        assert!(active.diffuse_field_enabled());
        assert_eq!(engine.sample_pos, 91_337);
        assert_eq!(engine.render_epoch, 211);
        for (index, (direct, near_reference, continuous)) in baselines.iter().enumerate() {
            let source = &engine.sources[&format!("obj:{index}")];
            let current_direct = source.direct.as_ref().unwrap();
            assert!(current_direct.same_active_filter_as(direct));
            assert!(
                current_direct
                    .near_reference
                    .as_ref()
                    .unwrap()
                    .same_active_filter_as(near_reference)
            );
            assert!(
                source
                    .continuous
                    .as_ref()
                    .unwrap()
                    .same_active_filter_as(continuous)
            );
        }

        let update = synthetic_update(layout, 0.5);
        engine.apply_spatial_cue_update(update).unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        for (index, (direct, near_reference, continuous)) in baselines.iter().enumerate() {
            let source = &engine.sources[&format!("obj:{index}")];
            let current_direct = source.direct.as_ref().unwrap();
            assert!(!current_direct.same_active_filter_as(direct));
            assert!(
                !current_direct
                    .near_reference
                    .as_ref()
                    .unwrap()
                    .same_active_filter_as(near_reference)
            );
            assert!(
                !source
                    .continuous
                    .as_ref()
                    .unwrap()
                    .same_active_filter_as(continuous)
            );
        }
    }

    #[test]
    fn diffuse_field_toggle_refreshes_near_reference_and_continuous_sources() {
        let layout = vbap::LayoutId::Dolby7_1_4;
        let position = [-0.6, 0.7, 0.2];
        let mut initial_set = NativeHrtfSet::synthetic(24, 96, 768).unwrap();
        initial_set.configure_spatial_cues(layout).unwrap();
        let solver = vbap::VbapSolver::with_layout(layout);
        let bus = BusRenderer::new(&initial_set, &solver, 0.0).unwrap();

        let mut engine = Engine::new(48_000, 2);
        engine.layout = layout;
        engine.vbap = solver;
        engine.active_hrtf_set = Some(initial_set.clone());
        engine.bus_renderer = Some(bus);

        let direct = direct_source_fixture(&mut initial_set, layout, position, 0.0);
        let near_reference = direct_source_fixture(&mut initial_set, layout, position, 0.0);
        let continuous = continuous_source_fixture(&mut initial_set, layout, position);
        let baseline_direct = direct_source_fixture(&mut initial_set, layout, position, 0.0);
        let baseline_near = direct_source_fixture(&mut initial_set, layout, position, 0.0);
        let baseline_continuous = continuous_source_fixture(&mut initial_set, layout, position);

        let mut source = Source {
            kind: crate::SourceKind::Object,
            position,
            ..Default::default()
        };
        source.direct = Some(Box::new(direct));
        source.direct.as_mut().unwrap().near_reference = Some(Box::new(near_reference));
        source.continuous = Some(Box::new(continuous));
        engine.sources.insert("obj:0".into(), source);

        engine
            .set_listening_profile(crate::listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
        assert!(
            engine
                .active_hrtf_set
                .as_ref()
                .unwrap()
                .diffuse_field_enabled()
        );
        let source = &engine.sources["obj:0"];
        let direct = source.direct.as_ref().unwrap();
        assert!(!direct.same_active_filter_as(&baseline_direct));
        assert!(
            !direct
                .near_reference
                .as_ref()
                .unwrap()
                .same_active_filter_as(&baseline_near)
        );
        assert!(
            !source
                .continuous
                .as_ref()
                .unwrap()
                .same_active_filter_as(&baseline_continuous)
        );
    }
}
