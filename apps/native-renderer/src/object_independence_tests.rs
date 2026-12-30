//! Post-decode object-rendering contracts, independent of codec branding.
//! The oracle is the sum of separately rendered native scenes, not another mixer.
//! Nonlinear programme/common processing is disabled explicitly. No media is saved.
use super::*;
use serde_json::{Value, json};

const FRAMES: usize = 20_480;
const SOURCES: usize = 8;
const ACTIVE: usize = 3;

#[derive(Clone, Copy, Debug)]
enum Signal {
    Independent,
    Correlated,
    Antiphase,
}

fn source(index: usize, extended: bool) -> Source {
    let positions = [[-0.6, 0.8, 0.0], [0.6, -0.8, 0.3], [0.0, 0.25, 0.97]];
    let mut s = Source {
        kind: SourceKind::Object,
        object_id: Some(100 + index as u32 * 7),
        position: positions[index % ACTIVE],
        extent: if extended {
            [0.4, 0.25, 0.15]
        } else {
            [0.0; 3]
        },
        spread: if extended { 0.3 } else { 0.0 },
        diffuse: if extended { 0.25 } else { 0.0 },
        gain: 0.7,
        target_gain: 0.7,
        availability: 1.0,
        availability_target: 1.0,
        ..Default::default()
    };
    s.spatial_events.insert(
        577,
        SpatialEvent {
            position: positions[(index + 1) % ACTIVE],
            spread: if extended { 0.5 } else { 0.0 },
            extent: if extended { [0.6, 0.3, 0.2] } else { [0.0; 3] },
            diffuse: if extended { 0.4 } else { 0.0 },
            horizontal_only: false,
            zone_exclusion: Default::default(),
            distance_m: None,
            distance_infinite: false,
            depth_only: false,
            ramp: 1729,
        },
    );
    s.gain_events.insert(
        3333,
        GainEvent {
            gain: 0.3,
            ramp: 477,
        },
    );
    s.mute_events.insert(8193, true);
    s.mute_events.insert(9999, false);
    s
}

fn pcm(index: usize, signal: Signal) -> Vec<f32> {
    let seed_index = match signal {
        Signal::Independent => index,
        _ => 0,
    };
    let mut seed = 0x134e_57abu32.wrapping_add(seed_index as u32 * 7919);
    (0..FRAMES)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let x = (f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0) as f32;
            let sign = if matches!(signal, Signal::Antiphase) && index % 2 == 1 {
                -1.0
            } else {
                1.0
            };
            // The last five declared objects stay silent. They force the production
            // source-major mixer without contributing to the independent oracle.
            if index >= ACTIVE || i >= 11_000 {
                0.0
            } else {
                x * sign * 0.0003
            }
        })
        .collect()
}

fn engine(
    set: &hrtf::NativeHrtfSet,
    layout: vbap::LayoutId,
    codec: &str,
    fast: bool,
    enhanced_width: bool,
) -> Engine {
    let mut e = Engine::new(48_000, 2);
    e.set_layout(layout).unwrap();
    e.replace_hrtf(set.clone(), 0.04).unwrap();
    e.set_spatial_enhancement(enhanced_width).unwrap();
    // Retain the actual enhanced width filter, but isolate it from nonlinear
    // programme-wide adaptation and transient-dependent reflection gating.
    e.authored.source_spatial_handled = true;
    e.bus_renderer
        .as_mut()
        .unwrap()
        .bypass_presentation_for_diagnostics();
    e.set_spatial_balance(false);
    e.program_enabled = false;
    e.front_common.enabled = false;
    e.set_direct_objects(true).unwrap();
    e.set_directional_hrtf(true);
    e.set_program_codec(codec.into());
    e.source_extent = source_extent::Settings {
        enabled: true,
        width: 0.0,
        diffusion: 0.0,
    };
    e.direct_mix = 1.0;
    e.disable_fast_objects = !fast;
    e.set_output_volume(1.0, true);
    e.set_master_preamp_db(0.0).unwrap();
    e.head_pose = Some([
        0.0,
        0.0,
        (7.5_f32.to_radians()).sin(),
        (7.5_f32.to_radians()).cos(),
    ]);
    e.output_active = true;
    e.paused = false;
    e
}

fn render(
    set: &hrtf::NativeHrtfSet,
    layout: vbap::LayoutId,
    codec: &str,
    fast: bool,
    extended: bool,
    signal: Signal,
    only: Option<usize>,
    chunk: usize,
) -> (Vec<f32>, Value) {
    render_policy(
        set,
        layout,
        codec,
        fast,
        extended,
        signal,
        only,
        chunk,
        false,
        false,
        false,
        0.0,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_policy(
    set: &hrtf::NativeHrtfSet,
    layout: vbap::LayoutId,
    codec: &str,
    fast: bool,
    extended: bool,
    signal: Signal,
    only: Option<usize>,
    chunk: usize,
    dry_extent: bool,
    diffuse_field_tuning: bool,
    per_source_diffuse_field: bool,
    extent_diffusion: f32,
    directional_hrtf: bool,
) -> (Vec<f32>, Value) {
    let mut e = engine(set, layout, codec, fast, extended);
    if !directional_hrtf {
        e.set_directional_hrtf(false);
    }
    e.source_extent.diffusion = extent_diffusion;
    if diffuse_field_tuning {
        e.set_listening_profile(listening_profile::Settings {
            diffuse_field_tuning: true,
            per_source_diffuse_field,
            ..Default::default()
        })
        .unwrap();
        e.bus_renderer
            .as_mut()
            .unwrap()
            .bypass_presentation_for_diagnostics();
    }
    for index in 0..SOURCES {
        if only.is_some_and(|selected| index != selected) {
            continue;
        }
        let mut s = source(index, extended);
        if dry_extent {
            s.diffuse = 0.0;
            for event in s.spatial_events.values_mut() {
                event.diffuse = 0.0;
            }
        }
        s.samples.write(0, 0, &pcm(index, signal));
        let key = format!("obj:{}", 100 + index * 7);
        e.sources.insert(key.clone(), s);
        e.route_source_now(&key, 0).unwrap();
    }
    let initial_positions: HashMap<_, _> = e
        .sources
        .iter()
        .filter_map(|(id, source)| {
            source
                .object_id
                .is_some_and(|object_id| object_id < 121)
                .then(|| (id.clone(), source.position))
        })
        .collect();
    let mut moved_objects = std::collections::HashSet::new();
    let mut motion_blocks = 0_u64;
    let mut out = vec![0.0; FRAMES * 2];
    for block in out.chunks_mut(chunk * 2) {
        e.render_into(block, 2);
        for (id, source) in &e.sources {
            if source.object_id.is_some_and(|object_id| object_id < 121) {
                if source.motion.is_some() {
                    motion_blocks += 1;
                }
                if initial_positions
                    .get(id)
                    .is_some_and(|initial| *initial != source.position)
                {
                    moved_objects.insert(id.clone());
                }
            }
        }
    }
    let mut moved_objects: Vec<_> = moved_objects.into_iter().collect();
    moved_objects.sort();
    assert_eq!(e.sample_pos, FRAMES as u64, "native source clock stalled");
    assert!(out.iter().all(|x| x.is_finite()));
    assert_eq!(
        e.output_dynamics.gain_db(),
        0.0,
        "nonlinear output gain invalidates the oracle"
    );
    assert_eq!(
        e.peak_guard.diagnostic_gain(),
        1.0,
        "peak protection invalidates the oracle"
    );
    assert!(!e.front_common.enabled && !e.spatial_balance.enabled && !e.program_enabled);
    assert!(
        !e.bus_renderer
            .as_ref()
            .unwrap()
            .presentation_active_for_diagnostics()
    );
    for s in e
        .sources
        .values()
        .filter(|s| s.object_id.is_some_and(|id| id < 121))
    {
        if directional_hrtf {
            let route = s
                .continuous
                .as_ref()
                .unwrap()
                .applied_route_for_audit()
                .unwrap();
            assert_eq!(
                route.0.perceptual_width, extended,
                "width model was not exercised"
            );
        }
    }
    let peak = out.iter().map(|x| x.abs()).fold(0.0f32, f32::max);
    let tail_energy = out[14_336 * 2..]
        .iter()
        .map(|v| f64::from(*v).powi(2))
        .sum::<f64>();
    let mut motion: Vec<_> = e
        .sources
        .iter()
        .filter(|(_, source)| source.object_id.is_some_and(|id| id < 121))
        .map(|(id, source)| {
            json!({
                "id": id,
                "position": source.position,
                "extent": source.extent,
                "spread": source.spread,
                "diffuse": source.diffuse,
                "gain": source.gain,
                "motionActive": source.motion.is_some(),
                "pendingGainEvents": source.gain_events.len(),
            })
        })
        .collect::<Vec<_>>();
    motion.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    (
        out,
        json!({"peak":peak,"tailEnergy":tail_energy,"sourceMajorBlocks":e.fast_object_blocks,
        "routeUpdates":e.route_update_count,"clock":e.sample_pos,"motion":motion,
        "motionBlocks":motion_blocks,"movedObjects":moved_objects,
        "diffuseField":e.hrtf_diffuse_field_enabled(),
        "perSourceDiffuseField":e.hrtf_per_source_diffuse_field_enabled(),
        "sourceDiffusionMix":e.sources.values()
            .filter(|source| source.object_id.is_some_and(|id| id < 121))
            .map(|source| source.diffusion_mix)
            .fold(0.0_f32, f32::max)}),
    )
}

#[test]
fn fused_shared_extent_is_independent_through_native_mixers_and_codec_labels() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        let mut oracle = vec![0.0; FRAMES * 2];
        for index in 0..ACTIVE {
            let (solo, _) = render_policy(
                &set,
                layout,
                "adm",
                false,
                true,
                Signal::Independent,
                Some(index),
                257,
                true,
                false,
                false,
                0.0,
                true,
            );
            for (total, value) in oracle.iter_mut().zip(solo) {
                *total += value;
            }
        }
        for (codec, fast, chunk) in [
            ("adm", false, 173),
            ("eac3", true, 1024),
            ("truehd", true, 257),
            ("mpegh", true, 1024),
            ("av3a", true, 257),
            ("ac4", true, 173),
            ("iamf", true, 257),
            ("dts", true, 1024),
            ("sdar", true, 257),
        ] {
            let (actual, state) = render_policy(
                &set,
                layout,
                codec,
                fast,
                true,
                Signal::Independent,
                None,
                chunk,
                true,
                false,
                false,
                0.0,
                true,
            );
            assert_eq!(state["sourceMajorBlocks"].as_u64().unwrap() > 0, fast);
            let error = compare(&actual, &oracle);
            assert!(
                error["maximumAbsoluteError"].as_f64().unwrap() < 2e-6,
                "{codec}: {error}"
            );
            assert!(
                error["relativeRmsError"].as_f64().unwrap() < 1e-4,
                "{codec}: {error}"
            );
        }
    }
}

#[test]
fn hrtf_diffuse_field_preserves_moving_objects_in_both_native_mixers() {
    let set = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        let (general, general_state) = render_policy(
            &set,
            layout,
            "adm",
            false,
            true,
            Signal::Independent,
            None,
            257,
            true,
            true,
            false,
            0.0,
            true,
        );
        let (source_major, source_major_state) = render_policy(
            &set,
            layout,
            "adm",
            true,
            true,
            Signal::Independent,
            None,
            1024,
            true,
            true,
            false,
            0.0,
            true,
        );
        assert!(
            source_major_state["sourceMajorBlocks"].as_u64().unwrap() > 0,
            "diffuse-field tuning did not exercise the source-major object mixer"
        );
        assert_eq!(
            general_state["routeUpdates"], source_major_state["routeUpdates"],
            "diffuse-field tuning changed moving-object route updates"
        );
        assert_eq!(
            general_state["motion"], source_major_state["motion"],
            "diffuse-field tuning changed an object's position, extent or gain trajectory"
        );
        assert!(
            general_state["motionBlocks"].as_u64().unwrap() > 0
                && source_major_state["motionBlocks"].as_u64().unwrap() > 0,
            "moving-object test did not observe motion while rendering"
        );
        assert_eq!(
            general_state["movedObjects"], source_major_state["movedObjects"],
            "diffuse-field tuning changed which objects moved during rendering"
        );
        assert_eq!(
            source_major_state["movedObjects"].as_array().unwrap().len(),
            ACTIVE,
            "active moving objects did not advance inside the render path"
        );
        for object in source_major_state["motion"].as_array().unwrap() {
            assert_eq!(object["motionActive"], false);
            assert_eq!(object["pendingGainEvents"], 0);
            assert!((object["gain"].as_f64().unwrap() - 0.3).abs() < 1e-6);
        }
        let error = compare(&source_major, &general);
        assert!(
            error["maximumAbsoluteError"].as_f64().unwrap() < 2e-6,
            "{layout:?}: {error}"
        );
        assert!(
            error["relativeRmsError"].as_f64().unwrap() < 1e-4,
            "{layout:?}: {error}"
        );
    }
}

fn compare(a: &[f32], b: &[f32]) -> Value {
    assert_eq!(a.len(), b.len());
    let max_error = a
        .iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    let reference = b.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>();
    let error = a
        .iter()
        .zip(b)
        .map(|(a, b)| f64::from(a - b).powi(2))
        .sum::<f64>();
    json!({"maximumAbsoluteError":max_error,"relativeRmsError":(error/reference.max(1e-30)).sqrt()})
}

fn independence(
    set: &hrtf::NativeHrtfSet,
    layout: vbap::LayoutId,
    extended: bool,
    signal: Signal,
) -> Value {
    let mut sum = vec![0.0; FRAMES * 2];
    for index in 0..ACTIVE {
        let (solo, state) = render(
            set,
            layout,
            "adm",
            false,
            extended,
            signal,
            Some(index),
            257,
        );
        assert_eq!(state["sourceMajorBlocks"], 0);
        assert!(state["peak"].as_f64().unwrap() > 1e-6, "silent oracle");
        for (total, value) in sum.iter_mut().zip(solo) {
            *total += value;
        }
    }
    let mut variants = Vec::new();
    for (fast, chunk) in [(false, 173), (true, 1024), (true, 257)] {
        let (mix, state) = render(set, layout, "adm", fast, extended, signal, None, chunk);
        assert_eq!(state["sourceMajorBlocks"].as_u64().unwrap() > 0, fast);
        let delta = compare(&mix, &sum);
        assert!(
            delta["maximumAbsoluteError"].as_f64().unwrap() < 2e-6,
            "object state differs from independent native renders: {layout:?}, extent={extended}, {signal:?}, fast={fast}, chunk={chunk}, {delta}"
        );
        assert!(
            delta["relativeRmsError"].as_f64().unwrap() < 1e-4,
            "low signal level concealed a relative object error: {delta}"
        );
        variants.push(json!({"fast":fast,"chunk":chunk,"difference":delta,"state":state}));
    }
    json!({"layout":layout.as_str(),"extended":extended,"signal":format!("{signal:?}"),"variants":variants})
}

#[test]
fn object_independence_survives_motion_width_diffusion_and_mute_in_both_mixers() {
    let set = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        for extended in [false, true] {
            for signal in [Signal::Independent, Signal::Correlated, Signal::Antiphase] {
                independence(&set, layout, extended, signal);
            }
        }
    }
}

#[test]
fn object_codec_labels_do_not_change_the_same_decoded_spatial_scene() {
    let set = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        let (reference, _) = render(
            &set,
            layout,
            "adm",
            true,
            true,
            Signal::Independent,
            None,
            1024,
        );
        // Deliberately post-decode: this verifies the common rendering contract,
        // not bitstream decoding or support for every profile of these formats.
        for codec in [
            "eac3", "truehd", "mpegh", "av3a", "ac4", "iamf", "dts", "sdar",
        ] {
            let (actual, state) = render(
                &set,
                layout,
                codec,
                true,
                true,
                Signal::Independent,
                None,
                257,
            );
            assert!(state["sourceMajorBlocks"].as_u64().unwrap() > 0);
            let delta = compare(&actual, &reference);
            assert!(
                delta["maximumAbsoluteError"].as_f64().unwrap() < 2e-6,
                "codec={codec}, {layout:?}: {delta}"
            );
        }
    }
}

#[test]
fn diffuse_field_and_source_diffusion_cover_360ra_ac4_joc_and_audio_vivid() {
    #[derive(Clone, Copy)]
    struct PathMode {
        name: &'static str,
        diffuse_field: bool,
        per_source: bool,
        extent_diffusion: f32,
        directional_hrtf: bool,
        legacy_diffusion_mix: bool,
    }

    let modes = [
        PathMode {
            name: "raw",
            diffuse_field: false,
            per_source: false,
            extent_diffusion: 0.0,
            directional_hrtf: true,
            legacy_diffusion_mix: false,
        },
        PathMode {
            name: "global",
            diffuse_field: true,
            per_source: false,
            extent_diffusion: 0.0,
            directional_hrtf: true,
            legacy_diffusion_mix: false,
        },
        PathMode {
            name: "per-source",
            diffuse_field: true,
            per_source: true,
            extent_diffusion: 0.0,
            directional_hrtf: true,
            legacy_diffusion_mix: false,
        },
        PathMode {
            name: "directional-diffuse-blend",
            diffuse_field: true,
            per_source: true,
            extent_diffusion: 0.35,
            directional_hrtf: true,
            legacy_diffusion_mix: false,
        },
        PathMode {
            name: "velvet-noise-diffuse-branch",
            diffuse_field: true,
            per_source: true,
            extent_diffusion: 0.35,
            directional_hrtf: false,
            legacy_diffusion_mix: true,
        },
    ];

    let raw = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    let mut prepared = raw.clone();
    prepared.set_diffuse_field_mode(true, true).unwrap();
    assert!(prepared.diffuse_field_enabled());
    assert!(prepared.per_source_diffuse_field_enabled());

    let render_path = |codec: &str, layout: vbap::LayoutId, mode: PathMode| {
        render_policy(
            &prepared,
            layout,
            codec,
            true,
            false,
            Signal::Independent,
            None,
            1024,
            false,
            mode.diffuse_field,
            mode.per_source,
            mode.extent_diffusion,
            mode.directional_hrtf,
        )
    };

    let mut references = std::collections::BTreeMap::new();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        for mode in modes {
            if mode.legacy_diffusion_mix {
                continue;
            }
            let (audio, state) = render_path("adm", layout, mode);
            assert_eq!(state["diffuseField"], mode.diffuse_field, "{}", mode.name);
            assert_eq!(
                state["perSourceDiffuseField"], mode.per_source,
                "{}",
                mode.name
            );
            assert!(
                state["peak"].as_f64().unwrap() > 1e-8,
                "{} produced a silent reference",
                mode.name
            );
            references.insert((layout.as_str().to_owned(), mode.name), audio);
        }
    }

    // These labels are applied directly to the decoded-scene Engine. The test
    // covers format-independent object rendering, not real bitstream decoding
    // or FrameRouter propagation. E-AC-3 and AC-4 represent the two JOC paths;
    // mpegh represents 360 Reality Audio and av3a Audio Vivid.
    let formats = [
        ("mpegh", vbap::LayoutId::Sony360Ra13),
        ("ac4", vbap::LayoutId::Dolby7_1_4),
        ("av3a", vbap::LayoutId::Dolby7_1_4),
        ("eac3", vbap::LayoutId::Dolby7_1_4),
    ];
    for (codec, layout) in formats {
        let mut outputs = Vec::new();
        for mode in modes {
            let (audio, state) = render_path(codec, layout, mode);
            assert_eq!(
                state["diffuseField"], mode.diffuse_field,
                "{codec}/{}",
                mode.name
            );
            assert_eq!(
                state["perSourceDiffuseField"], mode.per_source,
                "{codec}/{}",
                mode.name
            );
            if mode.legacy_diffusion_mix {
                assert!(
                    state["sourceDiffusionMix"].as_f64().unwrap() > 0.3,
                    "{codec}: velvet-noise diffuse branch was not engaged"
                );
            }
            // Dolby object codecs intentionally promote above-ceiling objects
            // to the continuous directional renderer even when the user turns
            // directional HRTF off. Other labels take the legacy bus path, so
            // the velvet-noise mode is checked within each format rather than
            // against the ADM label.
            if !mode.legacy_diffusion_mix {
                let reference = &references[&(layout.as_str().to_owned(), mode.name)];
                let delta = compare(&audio, reference);
                assert!(
                    delta["maximumAbsoluteError"].as_f64().unwrap() < 2e-6,
                    "{codec}/{} changed the common decoded-scene output: {delta}",
                    mode.name
                );
                assert!(
                    delta["relativeRmsError"].as_f64().unwrap() < 1e-4,
                    "{codec}/{} changed the common decoded-scene output: {delta}",
                    mode.name
                );
            }
            outputs.push((mode.name, audio));
        }
        for pair in outputs.windows(2) {
            let delta = compare(&pair[1].1, &pair[0].1);
            assert!(
                delta["maximumAbsoluteError"].as_f64().unwrap() > 1e-8,
                "{codec}: {} did not change the output relative to {}: {delta}",
                pair[1].0,
                pair[0].0
            );
            assert!(
                delta["relativeRmsError"].as_f64().unwrap() > 1e-4,
                "{codec}: {} did not materially change the output relative to {}: {delta}",
                pair[1].0,
                pair[0].0
            );
        }
    }
}

#[test]
fn an_unexcited_object_has_no_other_objects_audio_or_tail() {
    let set = hrtf::NativeHrtfSet::synthetic(24, 96, 768).unwrap();
    for diffuse_field_tuning in [false, true] {
        let mut e = engine(&set, vbap::LayoutId::Dolby7_1_4, "adm", true, true);
        if diffuse_field_tuning {
            e.set_listening_profile(listening_profile::Settings {
                diffuse_field_tuning: true,
                ..Default::default()
            })
            .unwrap();
            e.bus_renderer
                .as_mut()
                .unwrap()
                .bypass_presentation_for_diagnostics();
        }
        for index in 0..SOURCES {
            let mut s = source(index, true);
            s.samples.write(0, 0, &pcm(index, Signal::Correlated));
            let key = format!("obj:{}", 100 + index * 7);
            e.sources.insert(key.clone(), s);
            e.route_source_now(&key, 0).unwrap();
        }
        let mut block = [0.0; convolution::DEFAULT_PARTITION * 2];
        for _ in 0..FRAMES / convolution::DEFAULT_PARTITION {
            e.render_into(&mut block, 2);
            for index in ACTIVE..SOURCES {
                let s = &e.sources[&format!("obj:{}", 100 + index * 7)];
                let continuous = s
                    .continuous
                    .as_ref()
                    .expect("fixture did not enter per-object rendering");
                assert!(
                    continuous
                        .frames
                        .iter()
                        .all(|frame| frame.input == 0.0 && frame.output == [0.0; 2]),
                    "diffuseField={diffuse_field_tuning}: unexcited object {index} acquired another object's diffuse-field or convolution history"
                );
            }
        }
    }
}

#[test]
#[ignore = "explicit measured-HRTF object investigation; requires SDA_OBJECT_AUDIT_DIR"]
fn measured_object_independence_audit() {
    let directory = std::path::PathBuf::from(std::env::var_os("SDA_OBJECT_AUDIT_DIR").unwrap());
    assert!(directory.is_dir());
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    let mut rows = Vec::new();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        for extended in [false, true] {
            for signal in [Signal::Independent, Signal::Correlated, Signal::Antiphase] {
                rows.push(independence(&set, layout, extended, signal));
            }
        }
    }
    std::fs::write(directory.join("native-object-independence.json"), serde_json::to_vec_pretty(&json!({
        "baseline":BUILD_REVISION,"manifest":manifest,"sampleRate":48000,"frames":FRAMES,
        "scope":"Production native object HRTF, enhanced width when extended, and shared residual buses. Three active plus five silent objects. Post-decode synthetic PCM, real measured HRTFs. Programme/common/adaptive presentation disabled to isolate linear object state; not a listening test or codec decoder test. No media saved.",
        "scenes":rows
    })).unwrap()).unwrap();
}
