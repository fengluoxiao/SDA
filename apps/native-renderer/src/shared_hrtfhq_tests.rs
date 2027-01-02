//! Shared synthetic output contract; no copyrighted fixture or Apple runtime.
use super::*;
fn manifest() -> std::path::PathBuf {
    std::env::var_os("SDA_SHARED_PROFILE_MANIFEST").map(std::path::PathBuf::from)
        .unwrap_or_else(||std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json"))
}
fn render(layout:vbap::LayoutId,chunk:usize,mode:&str) -> Vec<f32> {
    render_recipe(layout,chunk,mode,false)
}
fn render_recipe(layout:vbap::LayoutId,chunk:usize,mode:&str,explicit:bool) -> Vec<f32> {
    render_rear_recipe(layout,chunk,mode,explicit,0.0)
}
fn render_rear_recipe(layout:vbap::LayoutId,chunk:usize,mode:&str,explicit:bool,rear_db:f32) -> Vec<f32> {
    let is_bed=mode!="objects";
    let count=if mode=="stereo" {2} else {8};
    let labels=["FrontLeft","FrontRight","Center","SurroundLeft","SurroundRight","TopFrontLeft","TopRearRight","LFE"];
    const FRAMES:usize=98304;
    let mut e=Engine::new(48000,2);e.set_layout(layout).unwrap();
    e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap(),0.0).unwrap();
    if explicit {e.set_spatial_enhancement(true).unwrap();}
    e.set_direct_objects(true).unwrap();e.set_directional_hrtf(true);e.direct_mix=1.0;
    assert_eq!(e.spatial_layer_gain_db(),spatial_layer::EXTRA_AUXILIARY_GAIN_DB);
    assert_eq!(e.spatial_layer.rear_db,0.0);
    e.set_spatial_balance(false);e.front_common.enabled=false;
    e.set_master_preamp_db(-12.0).unwrap();
    e.set_program_codec(if mode=="stereo" {"alac"} else if layout==vbap::LayoutId::Dolby7_1_4 {"eac3"} else {"mpegh"}.into());
    e.spatial_layer.rear_db=rear_db;
    e.output_active=true;e.paused=false;
    for (index,position) in [[0.,1.,0.],[-1.,0.,1.],[1.,0.,1.],[0.,-1.,0.],[-1.,1.,0.],
        [1.,1.,0.],[-0.7,-1.,0.6],[0.4,0.7,-0.5]].into_iter().take(count).enumerate() {
        let id=format!("{}:{}",if is_bed {"bed"} else {"obj"},index+1);let mut state=0x12345678u32.wrapping_add(index as u32);
        let pcm:Vec<f32>=(0..FRAMES).map(|i| {state=state.wrapping_mul(1664525).wrapping_add(1013904223);
            if i<4096 {0.0} else {((state>>16) as i32-32768) as f32*(0.02/32768.0)}}).collect();
        let mut source=Source{kind:if is_bed {SourceKind::Bed} else {SourceKind::Object},
            object_id:(!is_bed).then_some(index as u32+1),bed_label:is_bed.then(||labels[index].to_string()),position,
            gain:1.,target_gain:1.,availability:1.,availability_target:1.,..Default::default()};
        if is_bed {Engine::set_source_route(&mut source,bed_route(labels[index],&e.vbap),0);}
        source.samples.write(0,0,&pcm);e.sources.insert(id.clone(),source);e.route_source_now(&id,0).unwrap();
    }
    let mut output=vec![0.;FRAMES*2];
    for start in (0..FRAMES).step_by(chunk) {
        if start==32768 || start==65536 {
            let q=std::f32::consts::FRAC_1_SQRT_2;
            e.head_pose=Some(if start==32768 {[0.,0.,q,q]} else {[q,0.,0.,q]});
            e.pose_route_base=e.head_pose;
            if start==65536 && !is_bed {e.sources.get_mut("obj:8").unwrap().position=[-0.8,-0.5,0.8];}
            let ids:Vec<_>=e.sources.keys().cloned().collect();for id in ids {e.route_source_now(&id,256).unwrap();}
        }
        e.render_into(&mut output[start*2..(start+chunk).min(FRAMES)*2],2);
    }
    assert_eq!(e.peak_guard.diagnostic_gain(),1.0);
    assert!(output.iter().all(|v|v.is_finite()));assert!(output.iter().any(|v|v.abs()>1e-5));
    assert_eq!(e.active_hrtf_set.as_ref().unwrap().spatial_cues_active(), layout!=vbap::LayoutId::Stereo2_0);
    assert_eq!(e.sources.len(),count);
    output
}
#[test]
fn shared_hrtfhq_synthetic_output_is_callback_partition_invariant() {
    for (name,layout,mode) in [("atmos",vbap::LayoutId::Dolby7_1_4,"objects"),("360ra",vbap::LayoutId::Sony360Ra13,"objects"),
        ("bed714",vbap::LayoutId::Dolby7_1_4,"beds"),("stereo",vbap::LayoutId::Stereo2_0,"stereo")] {
        let a=render(layout,128,mode);let b=render(layout,512,mode);
        let error=a.iter().zip(&b).map(|(a,b)|(a-b).abs()).fold(0.0f32,f32::max);
        assert!(error<2e-6,"callback partition changes shared {name} output: {error}");
        if let Some(root)=std::env::var_os("SDA_SHARED_PROFILE_PCM_DIR") {
            let root=std::path::PathBuf::from(root);std::fs::create_dir_all(&root).unwrap();
            let data:Vec<u8>=a.iter().flat_map(|v|v.to_le_bytes()).collect();
            std::fs::write(root.join(format!("{name}.f32")),data).unwrap();
        }
    }
}

#[test]
fn shared_hrtfhq_default_presentation_is_host_independent_and_reload_is_idempotent() {
    let mut e=Engine::new(48000,2);
    e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap(),0.0).unwrap();
    assert_eq!(e.master_preamp_db(),0.0);assert_eq!(e.spatial_layer_gain_db(),spatial_layer::EXTRA_AUXILIARY_GAIN_DB);
    assert_eq!(e.spatial_layer.main_restore_db,0.0);
    assert_eq!(e.spatial_preamp.target_db(),spatial_layer::MAIN_GAIN_DB);
    assert_eq!(e.spatial_layer.geometry,spatial_layer::Geometry::Front45);
    e.reset_session(0);assert_eq!(e.spatial_layer_gain_db(),spatial_layer::EXTRA_AUXILIARY_GAIN_DB,"track reset lost presentation defaults");
    e.set_spatial_enhancement(false).unwrap();
    e.replace_hrtf(hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap(),0.0).unwrap();
    assert_eq!(e.spatial_layer_gain_db(),0.0,"same-profile reload must retain an explicit override");
    let mut live=Engine::new(48000,2);
    live.configure_hrtf_preset(hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap(),0.0,true,true).unwrap();
    assert_eq!(live.spatial_layer_gain_db(),spatial_layer::EXTRA_AUXILIARY_GAIN_DB,"live preset path must apply the same recipe");
}

#[test]
fn shared_hrtfhq_default_matches_the_auditioned_presentation() {
    let automatic=render_recipe(vbap::LayoutId::Dolby7_1_4,128,"objects",false);
    let explicit=render_recipe(vbap::LayoutId::Dolby7_1_4,128,"objects",true);
    let error=automatic.iter().zip(&explicit).map(|(a,b)|(a-b).abs()).fold(0.0f32,f32::max);
    assert!(error<2e-6,"host defaults differ from the approved explicit recipe: {error}");
}

#[test]
fn shared_hrtfhq_depth_preserves_direct_and_respects_layout_and_user_room() {
    let original=hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4,vbap::LayoutId::Sony360Ra13] {
        let mut enabled=original.clone();enabled.configure_spatial_cues(layout).unwrap();
        let mut pure=original.diagnostic_without_shared_depth();pure.configure_spatial_cues(layout).unwrap();
        assert!(enabled.spatial_cues_active());assert!(!pure.spatial_cues_active());
        for s in vbap::speakers(layout) {
            let base=pure.mixed_speaker(s.name,layout.as_str(),s.azimuth as f64,s.elevation as f64,0.0).unwrap();
            let direct=enabled.mixed_speaker(s.name,layout.as_str(),s.azimuth as f64,s.elevation as f64,0.0).unwrap();
            let full=enabled.mixed_speaker(s.name,layout.as_str(),s.azimuth as f64,s.elevation as f64,enabled.effective_wet(0.0)).unwrap();
            for (a,b) in [(&base.0,&direct.0),(&base.1,&direct.1)] {
                assert_eq!(a.as_slice(),&b[..a.len()],"direct response changed: {}",s.name);
                assert!(b[a.len()..].iter().all(|x|*x==0.0));
            }
            assert!(full.0.iter().chain(&full.1).all(|x|x.is_finite()));
            assert!(full.0.iter().chain(&full.1).zip(direct.0.iter().chain(&direct.1)).any(|(a,b)|(a-b).abs()>1e-6));
        }
        enabled.configure_spatial_cues(vbap::LayoutId::Stereo2_0).unwrap();assert!(!enabled.spatial_cues_active());
        enabled.configure_spatial_cues(layout).unwrap();assert!(enabled.spatial_cues_active());
        enabled.configure_cinema(cinema::Settings{enabled:true,..Default::default()},None);
        enabled.configure_spatial_cues(layout).unwrap();assert!(!enabled.spatial_cues_active(),"user room must not acquire bundled residual");
    }
}

#[test]
fn shared_hrtfhq_reflections_follow_diffuse_field_delay_and_keep_their_tail() {
    let original=hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4,vbap::LayoutId::Sony360Ra13] {
        for (name,enabled,per_source) in [("off",false,false),("global",true,false),("per-source",true,true)] {
            let mut set=original.clone();
            set.set_diffuse_field_mode(enabled,per_source).unwrap();
            set.configure_spatial_cues(layout).unwrap();
            let speaker=&vbap::speakers(layout)[0];
            let delay=if enabled {diffuse_field::COMMON_DELAY} else {0};
            let direct=set.mixed_speaker(speaker.name,layout.as_str(),speaker.azimuth as f64,speaker.elevation as f64,0.).unwrap();
            let bank=shared_depth::merged_bank(layout).unwrap().unwrap();
            let mut expected=direct.clone();
            bank.add_with_delay(speaker.name,layout.as_str(),&mut expected.0,&mut expected.1,delay).unwrap();
            let actual=set.mixed_speaker(speaker.name,layout.as_str(),speaker.azimuth as f64,speaker.elevation as f64,set.effective_wet(0.)).unwrap();
            assert_eq!(actual.0.len(),expected.0.len(),"{:?} {name} left tail",layout);
            assert_eq!(actual.1.len(),expected.1.len(),"{:?} {name} right tail",layout);
            assert!(actual.0.iter().chain(&actual.1).zip(expected.0.iter().chain(&expected.1))
                .all(|(actual,expected)|(actual-expected).abs()<1e-7),"{:?} {name} reflection timing or gain changed",layout);
            assert!(actual.0.len()>=delay+bank.max_taps());
            if enabled {
                assert!(actual.0[delay..delay+bank.max_taps()].iter()
                    .zip(direct.0[delay..delay+bank.max_taps()].iter())
                    .any(|(actual,direct)|(actual-direct).abs()>1e-7),"{:?} {name} lost its delayed reflection tail",layout);
            }
        }
    }
}

#[test]
fn rear_candidate_engine_callback_head_pose_and_layouts() {
    for (layout,mode) in [(vbap::LayoutId::Dolby7_1_4,"objects"),(vbap::LayoutId::Sony360Ra13,"objects"),(vbap::LayoutId::Dolby7_1_4,"beds"),(vbap::LayoutId::Stereo2_0,"stereo")] {
        let a=render_rear_recipe(layout,128,mode,false,3.0);let b=render_rear_recipe(layout,512,mode,false,3.0);
        let error=a.iter().zip(&b).map(|(x,y)|(x-y).abs()).fold(0.0f32,f32::max);assert!(error<2e-6,"candidate callback partition error {error}");
        let base=render_rear_recipe(layout,128,mode,false,0.0);
        if mode=="stereo" {assert_eq!(a,base,"rear gain altered frontal stereo");}
        else {assert!(a.iter().zip(&base).any(|(a,b)|(a-b).abs()>1e-5),"candidate was not applied in {} {mode}",layout.as_str());}
    }
}

#[test]
fn shared_profile_residual_diagnostic_removes_the_integrated_bank() {
    let original = hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap();
    for layout in [vbap::LayoutId::Dolby7_1_4, vbap::LayoutId::Sony360Ra13] {
        let mut full = original.clone();
        full.configure_spatial_cues(layout).unwrap();
        let mut dry = full.diagnostic_without_spatial_residual();
        // Engine::replace_hrtf configures the profile again; the control must
        // survive this and keep lengths/active routing while removing residuals.
        dry.configure_cinema(Default::default(), None);
        dry.configure_spatial_cues(layout).unwrap();
        assert_eq!(full.speaker_filter_len(), dry.speaker_filter_len());
        assert_eq!(full.spatial_cues_active(), dry.spatial_cues_active());
        for speaker in vbap::speakers(layout) {
            let at = |set: &hrtf::NativeHrtfSet, wet| set.mixed_speaker(speaker.name,
                layout.as_str(), speaker.azimuth as f64, speaker.elevation as f64, wet).unwrap();
            let reference = at(&full, 0.);
            assert_eq!(at(&dry, dry.effective_wet(0.)), reference,
                "diagnostic still includes integrated residual: {} {}",layout.as_str(),speaker.name);
            assert_ne!(at(&full, full.effective_wet(0.)), reference);
        }
    }
}

#[test]
fn shared_lower_speakers_add_the_fixed_bank_without_subtracting_measured_direct() {
    let mut set=hrtf::NativeHrtfSet::load_calibrated(&manifest()).unwrap();
    let layout=vbap::LayoutId::Sony360Ra13;
    set.configure_spatial_cues(layout).unwrap();
    let bank=shared_depth::merged_bank(layout).unwrap().unwrap();
    let mut interpolated=0;
    for speaker in vbap::speakers(layout).iter().filter(|s|s.elevation<0.) {
        if !set.has_exact_measurement(speaker.azimuth as f64,speaker.elevation as f64) {interpolated+=1;}
        let pair=|wet|set.mixed_speaker(speaker.name,layout.as_str(),speaker.azimuth as f64,speaker.elevation as f64,wet).unwrap();
        let mut expected=pair(0.);
        bank.add(speaker.name,layout.as_str(),&mut expected.0,&mut expected.1).unwrap();
        let actual=pair(set.effective_wet(0.));
        let error=actual.0.iter().chain(&actual.1).zip(expected.0.iter().chain(&expected.1))
            .map(|(a,b)|(a-b).abs()).fold(0_f32,f32::max);
        assert!(error<1e-7,"{} loses direct sound when adding fixed residual: {error}",speaker.name);
    }
    assert!(interpolated>0,"test must cover a non-anchor lower speaker");
}

/// Explicit investigation against assets extracted from a shipped IPA. Compare
/// the callback output with measured dry responses plus the separate reflection
/// buses, including the >=8-source execution path. Never reads programme audio.
#[test]
#[ignore = "requires SDA_SHARED_PROFILE_MANIFEST and SDA_PACKAGED_HRTF_REPORT"]
fn packaged_hrtf_impulses_match_measured_direct_plus_reflection_buses() {
    let path = manifest();
    let report = std::path::PathBuf::from(std::env::var_os("SDA_PACKAGED_HRTF_REPORT").unwrap());
    assert!(!report.exists(), "preserve previous investigation receipts");
    let set = hrtf::NativeHrtfSet::load_calibrated(&path).unwrap();
    assert_eq!(set.subject_id.as_deref(), Some("apple-public-hrtfhq"));
    assert_eq!(set.simulation_shape().0, 542);
    const IMPULSE: usize = 12288;
    const FRAMES: usize = 24576;
    const AMPLITUDE: f32 = 0.005;
    let preamp = 10_f32.powf(-12. / 20.);
    let mut rows = Vec::new();
    for (az, el) in [(10_f64, 0_f64), (-90., 45.), (-180., -30.), (0., 90.)] {
        assert!(set.has_exact_measurement(az, el));
        for direct in [false, true] {
            let mut previous: Option<Vec<f32>> = None;
            for count in [1, 15] {
                let mut e = Engine::new(48000, 2);
                e.replace_hrtf(set.clone(), 0.).unwrap();
                e.set_spatial_enhancement(false).unwrap();
                e.set_spatial_balance(false);
                e.set_direct_objects(direct).unwrap();
                e.set_directional_hrtf(direct);
                e.set_program_codec("eac3".into());
                e.set_master_preamp_db(-12.).unwrap();
                e.direct_mix = if direct { 1. } else { 0. };
                e.output_active = true;
                e.paused = false;
                let (a, b) = (az.to_radians(), el.to_radians());
                let p = [(-a.sin()*b.cos()) as f32, (a.cos()*b.cos()) as f32, b.sin() as f32];
                for i in 0..count {
                    let id = format!("packaged-hrtf-synthetic-{i}");
                    let mut source = Source {kind:SourceKind::Object,position:p,gain:1.,target_gain:1.,
                        availability:1.,availability_target:1.,..Default::default()};
                    let mut input = vec![0.; FRAMES];
                    input[IMPULSE] = AMPLITUDE / count as f32;
                    source.samples.write(0,0,&input);
                    e.sources.insert(id.clone(),source);
                    e.route_source_now(&id,0).unwrap();
                }
                let active = e.active_hrtf_set.as_ref().unwrap();
                assert!(active.spatial_cues_active());
                let gains = e.vbap.pan(p,0.);
                let sky = el > f64::from(e.vbap.highest_elevation()) + 0.5;
                let directional = direct || sky;
                // For measured directions, the prepared measurement is an
                // independent target for the continuous interpolation path.
                let mut expected = if directional {
                    let ir = set.nearest(az,el).unwrap();
                    let n = ir.dry.len()/2;
                    (ir.dry[..n].to_vec(),ir.dry[n..].to_vec())
                } else { (Vec::new(),Vec::new()) };
                for (i,s) in vbap::speakers(e.layout).iter().enumerate() {
                    let wet = active.mixed_speaker(s.name,e.layout.as_str(),s.azimuth as f64,s.elevation as f64,e.hrtf_wet_weight).unwrap();
                    let dry = active.mixed_speaker(s.name,e.layout.as_str(),s.azimuth as f64,s.elevation as f64,0.).unwrap();
                    for (out,w,d) in [(&mut expected.0,&wet.0,&dry.0),(&mut expected.1,&wet.1,&dry.1)] {
                        out.resize(out.len().max(w.len()).max(d.len()),0.);
                        for k in 0..out.len() {
                            let sample = w.get(k).copied().unwrap_or(0.);
                            let residual = if directional { sample - d.get(k).copied().unwrap_or(0.) } else { sample };
                            out[k] += residual*gains[i];
                        }
                    }
                }
                let mut actual = vec![0.; FRAMES*2];
                // Unequal host callbacks; the 15-source case crosses the
                // separate native batch path with the same total input.
                for start in (0..FRAMES).step_by(384) {
                    e.render_into(&mut actual[start*2..(start+384).min(FRAMES)*2],2);
                }
                assert!(actual.iter().all(|v|v.is_finite()));
                assert_eq!(e.peak_guard.diagnostic_gain(),1.);
                let peak = |v:&[f32]|v.iter().enumerate().max_by(|a,b|a.1.abs().total_cmp(&b.1.abs())).unwrap().0;
                let left:Vec<_> = actual.chunks_exact(2).map(|p|p[0]/(AMPLITUDE*preamp)).collect();
                let right:Vec<_> = actual.chunks_exact(2).map(|p|p[1]/(AMPLITUDE*preamp)).collect();
                let delay = peak(&left) as isize - IMPULSE as isize - peak(&expected.0) as isize;
                assert!((0..4096).contains(&delay));
                let (mut maximum,mut error,mut power) = (0_f32,0_f64,0_f64);
                for (rendered,target) in [(&left,&expected.0),(&right,&expected.1)] {
                    for (i,v) in rendered.iter().enumerate() {
                        let at = i as isize - IMPULSE as isize - delay;
                        let want = if at>=0 {target.get(at as usize).copied().unwrap_or(0.)} else {0.};
                        maximum = maximum.max((v-want).abs());
                        error += f64::from(v-want).powi(2);
                        power += f64::from(want).powi(2);
                    }
                }
                let relative = (error/power).sqrt();
                let split_error = previous.as_ref().map(|single| single.iter().zip(&actual)
                    .map(|(a,b)|(a-b).abs()).fold(0_f32,f32::max));
                rows.push(serde_json::json!({"azimuth":az,"elevation":el,"requestedDirect":direct,
                    "objects":count,"dolbyAutoSkyFallback":!direct&&sky,"effectiveWet":e.hrtf_wet_weight,
                    "latencySamples":delay,"maximumFilterError":maximum,"relativeRmsError":relative,
                    "splitMaxPcmError":split_error,"guardGain":e.peak_guard.diagnostic_gain()}));
                assert!(maximum<1e-4 && relative<1e-4,"{az}/{el} direct={direct} count={count}: max={maximum} relative={relative}");
                if let Some(error) = split_error { assert!(error<1e-7,"source split changes transfer: {error}"); }
                previous = Some(actual);
            }
        }
    }
    std::fs::write(report,serde_json::to_vec_pretty(&serde_json::json!({
        "scope":"Host native synthetic transfer with packaged Apple HRTFHQ; spatial enhancement and programme balance disabled to isolate filters; fixed shared-depth/reference residual remains active. Not a device listening or acoustic correctness test.",
        "manifest":path,"songAudioRead":false,"pcmPersisted":false,"cases":rows
    })).unwrap()).unwrap();
}
