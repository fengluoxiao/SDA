//! Offline reproduction using decoded real-song PCM, not synthetic single tones.
use super::*;
use std::io::BufRead;

#[derive(serde::Deserialize)]
struct Frame {
    start: u64,
    labels: Vec<String>,
    channels: Vec<Vec<f32>>,
    events: Vec<NativeObjectEvent>,
}

#[test]
#[ignore = "requires SDA_MIX_FRAMES and SDA_PROBE_ROOM; real-song all-enabled summation audit"]
fn real_song_all_enabled_mix_equals_independent_channels() {
    let frames: Vec<Frame> = std::io::BufReader::new(std::fs::File::open(std::env::var("SDA_MIX_FRAMES").unwrap()).unwrap())
        .lines().take(160).map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../web/public/hrtf-dense/hrtf-set.json");
    let set = hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    let room = Arc::new(cinema::RoomProfile::load(&std::env::var("SDA_PROBE_ROOM").unwrap()).unwrap());
    let render = |only: Option<usize>, slow: bool| {
        let mut e = Engine::new(48000,2);
        e.replace_hrtf(set.clone(),0.04).unwrap();
        e.configure_room(cinema::Settings { enabled:true,..Default::default() },Some(room.clone())).unwrap();
        e.configure_near_field(near_field::Settings { enabled:true,metres_per_unit:1.0 }).unwrap();
        e.set_direct_objects(true).unwrap(); e.set_directional_hrtf(true); e.set_program_codec("eac3".into());
        e.output_active=true; e.paused=false; e.disable_fast_objects=slow;
        e.sample_pos=frames[0].start;
        let mut ids=Vec::new();
        for (ch,label) in frames[0].labels.iter().enumerate() {
            let object_id=label.strip_prefix("Obj_").and_then(|s|s.parse::<u32>().ok());
            let id=object_id.map_or_else(||format!("bed:{ch}"),|id|format!("obj:{id}"));
            if only.is_none_or(|c|c==ch) {
                e.sources.insert(id.clone(), Source { kind:if object_id.is_some(){SourceKind::Object}else{SourceKind::Bed},
                    object_id,bed_label:object_id.is_none().then(||label.clone()),gain:1.0,target_gain:1.0,
                    availability:1.0,availability_target:1.0,..Default::default() });
                e.route_source_now(&id,0).unwrap();
            }
            ids.push(id);
        }
        let fifo=stereo_fifo::StereoFifo::new(4096);
        let telemetry=RuntimeTelemetry::default();
        let mut pcm=Vec::new(); let mut shaded=0;
        for frame in &frames {
            let entries=frame.channels.iter().enumerate().filter(|(ch,_)|only.is_none_or(|c|c==*ch))
                .map(|(ch,a)|(ids[ch].clone(),a.clone())).collect();
            let events=frame.events.iter().filter(|event|e.sources.contains_key(&format!("obj:{}",event.id)))
                .cloned().collect();
            assert!(protocol::apply_render_command(&mut e,render_command::RenderCommand::PcmFrame {start:frame.start,entries,events},&fifo,&telemetry));
            let mut block=vec![0.;frame.channels[0].len()*2]; e.render_into(&mut block,2); pcm.extend(block);
            shaded+=e.sources.values().filter(|s|s.occlusion_targets.iter().any(|a|*a<0.999)).count();
        }
        println!("only={only:?} slow={slow} fast_blocks={} shaded={shaded}",e.fast_object_blocks);
        pcm
    };
    let all=render(None,false); let slow=render(None,true);
    let mut sum=vec![0.;all.len()];
    for ch in 0..frames[0].labels.len() { for (a,b) in sum.iter_mut().zip(render(Some(ch),false)) {*a+=b;} }
    let compare=|name:&str,b:&[f32]| {
        let max=all.iter().zip(b).map(|(a,b)|(a-b).abs()).fold(0f32,f32::max);
        let rms=(all.iter().zip(b).map(|(a,b)|f64::from(a-b).powi(2)).sum::<f64>()/all.len() as f64).sqrt();
        println!("{name}: max={max} rms={rms}"); max
    };
    let slow_error=compare("parallel vs general",&slow);
    compare("all vs separate channels before master protection",&sum);
    // Solo outputs already contain the guard's 240-frame delay, but none
    // reaches its ceiling. Reconstruct the sum before that delay and apply
    // the shared master guard once, exactly as the full mix does.
    assert!(sum.iter().all(|v|v.is_finite()));
    let delay=240*2;
    let mut guard=dsp::StereoPeakGuard::new(48000);
    let mut protected=Vec::with_capacity(sum.len());
    for frame in sum[delay..].chunks_exact(2) { protected.extend(guard.process(frame[0],frame[1])); }
    let guard_error=all[..protected.len()].iter().zip(&protected)
        .map(|(a,b)|(a-b).abs()).fold(0f32,f32::max);
    println!("all vs separately rendered sum through master guard: max={guard_error}");
    if let Ok(directory)=std::env::var("SDA_MIX_OUTPUT") {
        std::fs::create_dir_all(&directory).unwrap();
        for (name,pcm) in [("all",&all),("sum",&sum),("general",&slow)] {
            std::fs::write(std::path::Path::new(&directory).join(format!("{name}.f32")),
                pcm.iter().flat_map(|v|v.to_le_bytes()).collect::<Vec<_>>()).unwrap();
            println!("{name} peak={}",pcm.iter().map(|v|v.abs()).fold(0f32,f32::max));
        }
    }
    assert!(slow_error<5e-6,"parallel mixer changes output");
    assert!(guard_error<5e-6,"mixed signal differs beyond the shared peak guard");
}

/// Current-profile investigation, with decoded scene PCM carried only by a
/// child-process stdout pipe. No fixture export or playback integration.
#[test]
#[ignore = "requires SDA_SCENE_PIPE, SDA_SCENE_INPUTS, SDA_SCENE_STAGE_REPORT"]
fn real_joc_scene_stage_ablation() {
    run_joc_scene_stage_ablation();
}

pub fn run_joc_scene_stage_ablation() {
    use std::io::Read;
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Metadata {
        start: u64,
        sample_rate: u32,
        labels: Vec<String>,
        events: Vec<NativeObjectEvent>,
        program_loudness: Option<serde_json::Value>,
        reference_loudness: Option<serde_json::Value>,
    }
    struct SceneFrame { metadata: Metadata, channels: Vec<Vec<f32>> }
    fn u32_from(input: &mut impl Read) -> u32 {
        let mut bytes = [0; 4];input.read_exact(&mut bytes).unwrap();u32::from_le_bytes(bytes)
    }
    fn difference(a: &[f32], b: &[f32]) -> serde_json::Value {
        assert_eq!(a.len(),b.len());
        let (mut aa,mut bb,mut ab,mut ee,mut maximum)=(0_f64,0_f64,0_f64,0_f64,0_f32);
        // Skip initial graph/source warmup equally; never fit a moving gain.
        for (&a,&b) in a.iter().zip(b).skip(48000*2) {
            let (x,y)=(f64::from(a),f64::from(b));
            aa+=x*x;bb+=y*y;ab+=x*y;ee+=(x-y).powi(2);maximum=maximum.max((a-b).abs());
        }
        assert!(aa>1e-20 && bb>1e-20,"silent comparison");
        serde_json::json!({"relativeRmsDifference":(ee/bb).sqrt(),"maximumPcmDifference":maximum,
            "correlation":ab/(aa*bb).sqrt(),"energyDifferenceDb":10.*(aa/bb).log10()})
    }
    let executable = std::path::PathBuf::from(std::env::var_os("SDA_SCENE_PIPE").unwrap());
    let inputs: Vec<String> = serde_json::from_str(&std::env::var("SDA_SCENE_INPUTS").unwrap()).unwrap();
    assert!((1..=7).contains(&inputs.len()));
    let manifest = std::path::PathBuf::from(std::env::var_os("SDA_SHARED_PROFILE_MANIFEST").unwrap());
    let report = std::path::PathBuf::from(std::env::var_os("SDA_SCENE_STAGE_REPORT").unwrap());
    assert!(!report.exists());
    let head_turns=std::env::var("SDA_SCENE_HEAD_TURNS").as_deref()==Ok("1");
    let route_only=std::env::var("SDA_SCENE_ROUTE_ONLY").as_deref()==Ok("1");
    let direct_level_only=std::env::var("SDA_SCENE_DIRECT_LEVEL_ONLY").as_deref()==Ok("1");
    let triangle_only=std::env::var("SDA_SCENE_TRIANGLE_ONLY").as_deref()==Ok("1");
    let original = hrtf::NativeHrtfSet::load_calibrated(&manifest).unwrap();
    assert_eq!(original.subject_id.as_deref(),Some("apple-public-hrtfhq"));
    let mut records=Vec::new();
    let input_count=inputs.len();
    for input in inputs {
        let input_name=std::path::Path::new(&input).file_name().unwrap().to_string_lossy().into_owned();
        let decoded=std::process::Command::new(&executable).args([&input,"250"]).output().unwrap();
        assert!(decoded.status.success(),"{}",String::from_utf8_lossy(&decoded.stderr));
        assert!(decoded.stdout.len()<128*1024*1024);
        let mut reader=std::io::Cursor::new(decoded.stdout.as_slice());
        let mut magic=[0;10];reader.read_exact(&mut magic).unwrap();assert_eq!(&magic,b"SDASCENE1\n");
        let mut frames=Vec::new();
        while reader.position()<decoded.stdout.len() as u64 {
            let n=u32_from(&mut reader) as usize;assert!(n<128*1024);
            let mut json=vec![0;n];reader.read_exact(&mut json).unwrap();
            let metadata:Metadata=serde_json::from_slice(&json).unwrap();assert_eq!(metadata.sample_rate,48000);
            let channels=u32_from(&mut reader) as usize;let count=u32_from(&mut reader) as usize;
            assert!((1..=128).contains(&channels) && (1..=6144).contains(&count));
            assert_eq!(metadata.labels.len(),channels);
            let pcm=(0..channels).map(|_|(0..count).map(|_| {
                let mut raw=[0;4];reader.read_exact(&mut raw).unwrap();let value=f32::from_le_bytes(raw);
                assert!(value.is_finite());value
            }).collect()).collect();
            frames.push(SceneFrame{metadata,channels:pcm});
        }
        assert_eq!(frames.len(),250);
        let labels=&frames[0].metadata.labels;
        assert!(labels.iter().any(|s|s.starts_with("Obj_")));
        assert_eq!(frames[0].metadata.start,0);
        // Match VolumeBalance's first usable decoded speaker reference and
        // fixed startup target. Dialnorm alone is not this app's balance gain.
        let selected_reference=frames.iter().filter_map(|f|f.metadata.reference_loudness.as_ref())
            .find(|r|r["blocks"].as_u64().unwrap()>=57 && r["integratedLufs"].as_f64().is_some_and(f64::is_finite))
            .expect("excerpt must include the first eligible reference");
        let lufs=selected_reference["integratedLufs"].as_f64().unwrap();
        let target=(-18.-lufs).clamp(-60.,60.).min(0.);
        let selected_gain_db=selected_reference["truePeakDbtp"].as_f64().filter(|v|v.is_finite())
            .map_or(target,|peak|target.min(-1.-peak));
        let mut baseline=None;
        let mut default=None;
        let mut variants=Vec::new();
        let triangle_hasher=std::collections::hash_map::RandomState::new();
        for mode in ["baseline","default","default-slow","linear-triangles","legacy-direct-level","legacy-routes","legacy-reference","legacy-order","legacy-pipeline","without-front-common","without-detail","without-field","without-residual"]
            .into_iter().filter(|mode|if triangle_only {matches!(*mode,"default"|"default-slow"|"linear-triangles")}
                else if *mode=="linear-triangles" {false}
                else if direct_level_only {matches!(*mode,"baseline"|"default"|"default-slow"|"legacy-direct-level")}
                else {!route_only||matches!(*mode,"baseline"|"default"|"default-slow"|"legacy-routes")}) {
            let mut set=original.clone();
            if mode=="linear-triangles" {set=set.diagnostic_linear_triangle_search();}
            if mode=="without-residual" {set=set.diagnostic_without_spatial_residual();}
            let mut e=Engine::new(48000,2);
            if triangle_only {e.sources=HashMap::with_hasher(triangle_hasher.clone());}
            e.replace_hrtf(set,0.).unwrap();
            e.set_spatial_enhancement(mode!="baseline").unwrap();
            e.set_direct_objects(true).unwrap();e.set_directional_hrtf(true);e.direct_mix=1.;
            e.set_program_codec("eac3".into());
            e.program_enabled=true;e.apple_loudness=true;
            e.disable_fast_objects=mode=="default-slow";
            e.legacy_direct_route_level=mode=="legacy-direct-level";
            if mode=="legacy-reference" || mode=="legacy-pipeline" {e.front_common.use_legacy_reference_for_diagnostics();}
            if mode=="legacy-routes" || mode=="legacy-pipeline" {e.front_common.use_legacy_reflection_routes_for_diagnostics();}
            if mode=="legacy-order" || mode=="legacy-pipeline" {e.bus_renderer.as_mut().unwrap().use_legacy_presentation_order_for_diagnostics();}
            if mode=="without-front-common" {e.front_common.enabled=false;}
            if mode=="without-detail" {
                e.auxiliary_balance=auxiliary_balance::AuxiliaryBalance::with_policy(48000,
                    auxiliary_balance::Policy{maximum_cut_db:0.,..Default::default()});
            }
            if mode=="without-field" {e.bus_renderer.as_mut().unwrap().bypass_presentation_for_diagnostics();}
            let fifo=stereo_fifo::StereoFifo::new(4096);let telemetry=RuntimeTelemetry::default();
            let mut ids=Vec::new();
            for (ch,label) in labels.iter().enumerate() {
                let object=label.strip_prefix("Obj_").and_then(|s|s.parse::<u32>().ok());
                let id=object.map_or_else(||format!("bed:{ch}"),|id|format!("obj:{id}"));
                assert!(protocol::apply_render_command(&mut e,render_command::RenderCommand::Command(
                    Command::AddSource{id:id.clone(),at:Some(0),bed_label:object.is_none().then(||label.clone())}),&fifo,&telemetry));
                ids.push(id);
            }
            e.program_metadata_gain=10_f32.powf(selected_gain_db as f32/20.);
            e.set_program_target(e.program_metadata_gain,true);
            e.output_active=true;e.paused=false;
            let mut targets=HashMap::<u32,NativeObjectEvent>::new();
            let mut output=Vec::new();let mut trace=Vec::new();let mut clock=0;
            let mut minimum_guard=1_f32;let mut maximum_ducking=0_f64;
            for frame in &frames {
                assert_eq!(frame.metadata.start,clock);assert_eq!(&frame.metadata.labels,labels);
                let events=frame.metadata.events.iter().filter_map(|event| {
                    // Same target/timestamp compaction used by FrameRouter for
                    // this room-anchored, point-source JOC corpus.
                    let redundant=targets.get(&event.id).is_some_and(|old| {
                        let mut same=event.clone();same.sample_pos=old.sample_pos;same.ramp_duration=old.ramp_duration;
                        same==*old && old.sample_pos+u64::from(if old.ramp_duration==0 {128}else{old.ramp_duration})<=event.sample_pos
                    });
                    if redundant {None} else {targets.insert(event.id,event.clone());Some(event.clone())}
                }).collect();
                let entries=ids.iter().cloned().zip(frame.channels.iter().cloned()).collect();
                assert!(protocol::apply_render_command(&mut e,render_command::RenderCommand::PcmFrame{start:clock,entries,events},&fifo,&telemetry));
                if head_turns {
                    // Deterministic native control injection, identical in each
                    // mode. This is not a sensor, predictor or device test.
                    let angle=if clock<96000 {0.} else {
                        25f64.to_radians()*((clock-96000)as f64/48000.*std::f64::consts::TAU/4.).sin()
                    }as f32/2.;
                    e.head_pose=Some([0.,0.,angle.sin(),angle.cos()]);e.pose_route_base=e.head_pose;
                    for id in &ids {e.route_source_now(id,1024).unwrap();}
                }
                let mut block=vec![0.;frame.channels[0].len()*2];e.render_into(&mut block,2);
                assert_eq!(e.bus_renderer.as_ref().unwrap().presentation_active_for_diagnostics(),
                    mode!="baseline"&&mode!="without-field","field ablation was overwritten by callback");
                assert!(block.iter().all(|v|v.is_finite()));
                minimum_guard=minimum_guard.min(e.peak_guard.diagnostic_gain());
                maximum_ducking=maximum_ducking.max(-e.output_dynamics.gain_db());
                let rms=(block.iter().map(|v|f64::from(*v).powi(2)).sum::<f64>()/block.len() as f64).sqrt();
                trace.push(serde_json::json!({"samplePos":clock,"rmsDbfs":20.*rms.max(1e-30).log10(),
                    "frontCommonMix":e.front_common.diagnostic_mix(),"frontCommonGain":e.front_common.gain,
                    "auxiliary":e.auxiliary_balance.levels(),"guardGain":e.peak_guard.diagnostic_gain(),
                    "outputDuckingDb":e.output_dynamics.gain_db(),
                    "fieldActive":e.bus_renderer.as_ref().unwrap().presentation_active_for_diagnostics()}));
                output.extend(block);clock+=frame.channels[0].len() as u64;
            }
            assert_eq!(e.sample_pos,clock);
            let against_default=default.as_ref().map(|v: &Vec<f32>|difference(&output,v));
            let against_baseline=baseline.as_ref().map(|v: &Vec<f32>|difference(&output,v));
            if mode=="default-slow" {
                let difference=against_default.as_ref().unwrap()["maximumPcmDifference"].as_f64().unwrap();
                assert!(difference<5e-6,"real JOC fast/slow mismatch: {difference}");
            }
            if mode=="linear-triangles" {
                assert_eq!(against_default.as_ref().unwrap()["maximumPcmDifference"].as_f64().unwrap(),0.,
                    "triangle search changed real JOC PCM");
            }
            variants.push(serde_json::json!({"mode":mode,"frames":clock,"fastObjectBlocks":e.fast_object_blocks,
                "firstNonzeroFrame":output.chunks_exact(2).position(|p|p.iter().any(|v|v.abs()>1e-9)),
                "minimumGuardGain":minimum_guard,"maximumOutputDuckingDb":maximum_ducking,
                "versusDefault":against_default,"versusBaseline":against_baseline,"trace":trace}));
            if mode=="baseline" {baseline=Some(output);} else if mode=="default" {default=Some(output);}
            eprintln!("real JOC stage complete: {input_name} {mode}");
        }
        records.push(serde_json::json!({"file":input_name,"labels":labels,
            "dialnorm":frames[0].metadata.program_loudness,"selectedReference":selected_reference,
            "selectedGainDb":selected_gain_db,"variants":variants}));
        std::fs::write(&report,serde_json::to_vec_pretty(&serde_json::json!({
            "scope":"Host native 250-frame JOC excerpts, packaged Apple profile, head scenario as recorded separately, volume balance and Apple alignment enabled, unchanged PCM/metadata. Research ablations are not replacement mixes or listening certification.",
            "headScenario":if head_turns {"injected-native-yaw-25deg-4s-after-2s"}else{"fixed"},
            "programmePcmPersisted":false,"complete":records.len()==input_count,"cases":records
        })).unwrap()).unwrap();
    }
}
