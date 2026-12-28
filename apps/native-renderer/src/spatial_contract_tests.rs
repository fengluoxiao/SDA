//! Direct physical-object level must not inherit a virtual-bus crossfade dip.
use super::*;

#[test]
fn point_hrtf_keeps_its_level_during_virtual_bus_crossfades_in_every_region() {
    let manifest=std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json");
    let set=hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    let mut failures=Vec::new();
    for layout in [vbap::LayoutId::Dolby7_1_4,vbap::LayoutId::Sony360Ra13] {
        for position in [[0.,1.,0.],[0.,-1.,0.],[0.,0.,1.]] {
            for level in [1.,0.5,0.] {
                for slow in [false,true] {
                    let mut e=Engine::new(48000,2);
                    e.set_layout(layout).unwrap();e.replace_hrtf(set.clone(),0.).unwrap();
                    e.set_spatial_enhancement(false).unwrap();
                    e.set_direct_objects(true).unwrap();e.set_directional_hrtf(true);
                    e.direct_mix=1.;e.disable_fast_objects=slow;
                    e.speaker_levels.fill(level);e.speaker_mutes.clear();
                    if level==0. {e.speaker_mutes=vbap::speakers(layout).iter().map(|speaker|speaker.name.into()).collect();}
                    for index in 0..10 {
                        let mut source=Source {kind:SourceKind::Object,object_id:Some(index),position,
                            gain:0.37,target_gain:0.37,availability:1.,availability_target:1.,
                            continuous_mix:1.,..Default::default()};
                        // This is the halfway state of an ordinary native
                        // linear route crossfade between orthogonal buses.
                        let target=e.vbap.pan(position,0.);
                        let other=target.iter().position(|gain|*gain==0.).unwrap();
                        let mut start=[0.;vbap::MAX_BUS_COUNT];start[other]=1.;
                        Engine::set_source_route(&mut source,RouteGains{buses:start,lfe:0.},0);
                        Engine::set_source_route(&mut source,RouteGains{buses:target,lfe:0.},1024);
                        Engine::advance_source_envelopes(&mut source,512);
                        source.samples.write(0,0,&[if index==0 {0.01}else{0.}]);
                        e.sources.insert(format!("obj:{index}"),source);
                    }
                    e.output_active=true;e.paused=false;e.render_into(&mut [0.;2],2);
                    let accepted_level=e.speaker_levels[0];
                    let source=&e.sources["obj:0"];
                    assert_eq!(source.fast_mixed,!slow,"fixture did not exercise both native mixers");
                    let route=source.continuous.as_ref().unwrap().effective_route().unwrap();
                    assert!((source.continuous.as_ref().unwrap().frames[0].input-0.0037).abs()<1e-8,"authored PCM gain changed");
                    let actual=e.active_hrtf_set.as_ref().unwrap().directional_dry_compact(route.0,route.1,route.2,route.3).unwrap();
                    let reference=e.active_hrtf_set.as_ref().unwrap().directional_dry_compact(route.0,route.1,
                        e.vbap.pan(position,0.),[0.;vbap::MAX_BUS_COUNT]).unwrap();
                    let energy=|pair:&(Vec<f32>,Vec<f32>)|pair.0.iter().chain(&pair.1).map(|v|f64::from(*v).powi(2)).sum::<f64>();
                    let ratio=(energy(&actual)/energy(&reference)).sqrt();
                    if (ratio-f64::from(accepted_level)).abs()>=1e-5 {
                        failures.push(format!("layout={} position={position:?} slow={slow} userLevel={level}: extra direct-level error={} dB",
                            layout.as_str(),20.*(ratio/f64::from(accepted_level).max(1e-12)).max(1e-12).log10()));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(),"{} direct-level failures:\n{}",failures.len(),failures.join("\n"));
}

#[test]
fn direct_reference_keeps_parallel_fades_and_individual_speaker_mutes() {
    for (start,end) in [(0.,1.),(1.,0.),(0.2,0.8),(0.8,0.2)] {
        let mut source=Source::default();let mut route=[0.;vbap::MAX_BUS_COUNT];route[0]=start;
        Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},0);
        route[0]=end;Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},1024);
        for i in 0..=1024 {
            let actual=Engine::continuous_route_gains(&source,&[1.;vbap::MAX_BUS_COUNT],true);
            assert!((actual[0]-(start+(end-start)*i as f32/1024.)).abs()<2e-5);
            Engine::advance_source_envelopes(&mut source,1);
        }
    }
    let mut source=Source::default();let mut route=[0.;vbap::MAX_BUS_COUNT];route[0]=1.;
    Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},0);
    route[0]=0.;route[1]=1.;Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},1024);
    Engine::advance_source_envelopes(&mut source,512);
    let mut levels=[1.;vbap::MAX_BUS_COUNT];levels[0]=0.;
    let gains=Engine::continuous_route_gains(&source,&levels,true);
    assert_eq!(gains[0],0.);assert!((gains[1]-std::f32::consts::FRAC_1_SQRT_2).abs()<1e-6);
}

#[test]
fn simultaneous_geometry_and_level_changes_keep_the_scalar_envelope_when_retargeted() {
    let levels=[1.;vbap::MAX_BUS_COUNT];
    let norm=|g:[f32;vbap::MAX_BUS_COUNT]|g.iter().map(|v|v*v).sum::<f32>().sqrt();
    for start in [0.,0.2,1.] {for end in [0.,0.5,1.] {
        let mut source=Source::default();let mut route=[0.;vbap::MAX_BUS_COUNT];route[0]=start;
        Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},0);
        route[0]=0.;route[1]=end;
        Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},512);
        for i in 0..128 {
            let actual=norm(Engine::continuous_route_gains(&source,&levels,true));
            assert!((actual-(start+(end-start)*i as f32/512.)).abs()<2e-5);
            Engine::advance_source_envelopes(&mut source,1);
        }
        let accepted=norm(Engine::continuous_route_gains(&source,&levels,true));
        route[1]=0.;route[2]=0.7;
        Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},1024);
        for i in 0..=1024 {
            let actual=norm(Engine::continuous_route_gains(&source,&levels,true));
            assert!((actual-(accepted+(0.7-accepted)*i as f32/1024.)).abs()<2e-5,
                "retargeted level changed: start={start} end={end} frame={i} actual={actual}");
            Engine::advance_source_envelopes(&mut source,1);
        }
    }}
}

#[test]
fn virtual_route_geometry_is_unchanged_and_legacy_control_retains_the_dip() {
    let mut source=Source::default();let mut route=[0.;vbap::MAX_BUS_COUNT];route[0]=1.;
    Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},0);
    route[0]=0.;route[1]=1.;Engine::set_source_route(&mut source,RouteGains{buses:route,lfe:0.},1024);
    Engine::advance_source_envelopes(&mut source,512);
    let original=source.bus_gains;
    let legacy=Engine::continuous_route_gains(&source,&[1.;vbap::MAX_BUS_COUNT],false);
    assert_eq!(legacy,original);assert_eq!(legacy[0],0.5);assert_eq!(legacy[1],0.5);
    let corrected=Engine::continuous_route_gains(&source,&[1.;vbap::MAX_BUS_COUNT],true);
    assert!((corrected.iter().map(|v|v*v).sum::<f32>()-1.).abs()<1e-6);
    assert_eq!(source.bus_gains,original);
    for i in 0..vbap::MAX_BUS_COUNT {
        assert!((corrected[i]-legacy[i]*std::f32::consts::SQRT_2).abs()<1e-6);
    }
}

#[test]
fn continuous_hrtf_projects_linear_motion_to_the_partition_midpoint() {
    let settings = source_extent::Settings {
        enabled: true,
        width: 0.1,
        diffusion: 0.2,
    };
    let mut source = Source {
        position: [0.0, 1.0, 0.0],
        extent: [0.0; 3],
        spread: 0.0,
        diffuse: 0.1,
        dolby_y_scale: 1.0,
        ..Default::default()
    };
    source.motion = Some(SpatialEvent {
        position: [1.0, 0.0, 0.0],
        spread: 0.5,
        extent: [0.6, 0.4, 0.2],
        diffuse: 0.9,
        horizontal_only: false,
        zone_exclusion: Default::default(),
        distance_m: None,
        distance_infinite: false,
        depth_only: false,
        ramp: 1024,
    });
    let direction =
        Engine::continuous_direction(&source, None, settings, true, 0, 512);
    assert!((direction.position[0] - 0.5).abs() < 1e-6);
    assert!((direction.position[1] - 0.5).abs() < 1e-6);
    assert!((direction.position[2] - 0.0).abs() < 1e-6);
    assert!((direction.diffuse - 0.5).abs() < 1e-6);
    let expected = source_extent::presentation_angles(
        [0.3, 0.2, 0.1],
        0.25,
        false,
        settings,
        true,
    );
    assert!((direction.width - expected[0]).abs() < 1e-5);
    assert!((direction.height - expected[1]).abs() < 1e-5);
    assert!((direction.depth - expected[2]).abs() < 1e-5);
}

#[test]
fn continuous_hrtf_projection_honors_queued_events_before_the_midpoint() {
    let initial_zone: std::sync::Arc<[adm_zone::Zone]> = std::sync::Arc::from([adm_zone::Zone::Cartesian {
        min: [-1.0, 0.0, -1.0],
        max: [-0.5, 0.5, 1.0],
    }]);
    let midpoint_zone: std::sync::Arc<[adm_zone::Zone]> = std::sync::Arc::from([adm_zone::Zone::Polar {
        min: [-90.0, -30.0],
        max: [-60.0, 30.0],
    }]);
    let mut source = Source {
        position: [0.0, 1.0, 0.0],
        dolby_y_scale: 1.0,
        zone_exclusion: initial_zone.clone(),
        ..Default::default()
    };
    source.motion = Some(SpatialEvent {
        position: [1.0, 0.0, 0.0],
        spread: 0.0,
        extent: [0.0; 3],
        diffuse: 0.8,
        horizontal_only: false,
        zone_exclusion: Default::default(),
        distance_m: None,
        distance_infinite: false,
        depth_only: false,
        ramp: 1024,
    });
    source.spatial_events.insert(
        256,
        SpatialEvent {
            position: [0.0, 0.0, 1.0],
            spread: 0.0,
            extent: [0.0; 3],
            diffuse: 1.0,
            horizontal_only: true,
            zone_exclusion: midpoint_zone.clone(),
            distance_m: None,
            distance_infinite: false,
            depth_only: false,
            ramp: 512,
        },
    );
    let direction = Engine::continuous_direction(
        &source,
        None,
        source_extent::Settings::default(),
        false,
        0,
        512,
    );
    assert!((direction.position[0] - 0.125).abs() < 1e-6);
    assert!((direction.position[1] - 0.375).abs() < 1e-6);
    assert_eq!(direction.position[2], 0.0);
    assert!(direction.horizontal_only);
    assert!((direction.diffuse - 0.6).abs() < 1e-6);
    let projected = Engine::project_source_motion(&source, 0, 512);
    assert_eq!(projected.zone_exclusion.as_ref(), midpoint_zone.as_ref());
}

#[test]
fn moving_object_applies_midpoint_hrtf_in_both_native_mixers() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json");
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    for fast in [true, false] {
        let mut engine = Engine::new(48_000, 2);
        engine.set_layout(vbap::LayoutId::Dolby7_1_4).unwrap();
        engine.replace_hrtf(set.clone(), 0.0).unwrap();
        engine.set_spatial_enhancement(false).unwrap();
        engine.set_direct_objects(true).unwrap();
        engine.set_directional_hrtf(true);
        engine.direct_mix = 1.0;
        engine.disable_fast_objects = !fast;
        engine.output_active = true;
        engine.paused = false;

        let mut source = Source {
            kind: SourceKind::Object,
            object_id: Some(1),
            position: [0.0, 1.0, 0.0],
            diffuse: 0.0,
            gain: 0.25,
            target_gain: 0.25,
            availability: 1.0,
            availability_target: 1.0,
            continuous_mix: 1.0,
            ..Default::default()
        };
        source.motion = Some(SpatialEvent {
            position: [1.0, 0.0, 0.0],
            spread: 0.0,
            extent: [0.0; 3],
            diffuse: 0.8,
            horizontal_only: false,
            zone_exclusion: Default::default(),
            distance_m: None,
            distance_infinite: false,
            depth_only: false,
            ramp: 1024,
        });
        source.samples.write(0, 0, &[0.001]);
        engine.sources.insert("obj:1".into(), source);
        // The source-major fast mixer is intentionally reserved for dense
        // scenes. Add silent eligible objects so this fixture exercises both
        // native mixers instead of silently falling back to the general path.
        for id in 2..=10 {
            let mut companion = Source {
                kind: SourceKind::Object,
                object_id: Some(id),
                position: [0.0, 1.0, 0.0],
                diffuse: 0.0,
                gain: 0.25,
                target_gain: 0.25,
                availability: 1.0,
                availability_target: 1.0,
                continuous_mix: 1.0,
                ..Default::default()
            };
            companion.motion = engine.sources["obj:1"].motion.clone();
            companion.samples.write(0, 0, &[0.0]);
            engine.sources.insert(format!("obj:{id}"), companion);
        }
        let mut output = vec![0.0; convolution::DEFAULT_PARTITION * 2];
        engine.render_into(&mut output, 2);

        let source = &engine.sources["obj:1"];
        assert_eq!(source.fast_mixed, fast);
        let route = source
            .continuous
            .as_ref()
            .unwrap()
            .applied_route_for_audit()
            .unwrap();
        assert!((route.0.position[0] - 0.5).abs() < 1e-5);
        assert!((route.0.position[1] - 0.5).abs() < 1e-5);
        assert!((route.0.diffuse - 0.4).abs() < 1e-5);
    }
}
