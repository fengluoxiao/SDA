use super::*;

fn engine(enabled:bool) -> MobileEngine {
    let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
    engine.pipeline=Some(RenderPipeline {
        commands:Arc::new(render_command::RenderCommandQueue::new(4096)),
        fifo:Arc::new(stereo_fifo::StereoFifo::new(4096)),
        telemetry:Arc::new(RuntimeTelemetry::default()),
    });
    engine.balance.enabled=enabled;engine
}
fn feed(engine:&mut MobileEngine,at:usize,level:f32) {
    let pcm:Vec<f32>=(at..at+1024).map(|i|level*(std::f32::consts::TAU*1000.*i as f32/48000.).sin()).collect();
    let frame=FrameData {codec:"mpegh",sample_rate:48000,sample_pos:at as u64,
        channels:vec![pcm.clone(),pcm.clone()],labels:vec!["L".into(),"R".into()],
        raw_bed_labels:vec!["L".into(),"R".into()],events:vec![],object_channels:vec![],
        reference_loudness:None,compatibility_bed:None,program_loudness:None,
        downmix_trims:vec![],ramp_duration:0};
    let pending=engine.balance.measure(frame,Some(vec![pcm.clone(),pcm]));
    engine.pending.lock().unwrap().push_back(pending);
    engine.drain_pending_into_pipeline().unwrap();
}
#[test]
fn first_frame_is_submitted_immediately_with_no_loudness_preparation() {
    for enabled in [false,true] {for level in [0.,0.4] {
        let mut e=engine(enabled);feed(&mut e,0,level);
        assert!(e.pending.lock().unwrap().is_empty(),"first frame was retained for analysis");
        assert!(!e.playback_status().preparing_audio);
        assert!(!e.balance.startup_measurement_ready());
        assert_eq!(e.balance.gain_db,0.);
        assert_eq!(e.balance.reference_policy(),balance::MPEGH_BALANCE_POLICY);
        assert!(e.pipeline.as_ref().unwrap().commands.pending_len_for_debug()>0);
    }}
}
#[test]
fn the_old_six_second_point_and_louder_sections_cannot_add_attenuation() {
    let mut e=engine(true);
    for at in (0..48000*9).step_by(1024) {
        feed(&mut e,at,if at<96000 {0.4} else {0.8});
        assert_eq!(e.balance.gain_db,0.);
        assert!(!e.playback_status().preparing_audio);
        assert!(e.pending.lock().unwrap().is_empty());
    }
    assert!(e.startup.lock().unwrap().started);
    e.finish().unwrap();assert!(e.balance.complete_measurement().is_none());
}
#[test]
fn short_eof_pause_seek_and_balance_toggles_keep_the_fixed_gain() {
    let mut short=engine(true);feed(&mut short,0,0.4);
    short.finish().unwrap();assert!(short.startup.lock().unwrap().started);
    let mut e=engine(true);e.set_paused(true).unwrap();
    for at in (0..24576).step_by(1024) {feed(&mut e,at,0.4);}
    assert!(!e.startup.lock().unwrap().started);
    e.set_paused(false).unwrap();assert!(e.startup.lock().unwrap().started);
    e.seek_stream(480000,480000).unwrap();
    for at in (480000..484096).step_by(1024) {feed(&mut e,at,0.8);}
    assert!(e.startup.lock().unwrap().started);
    for enabled in [false,true,false,true] {
        e.set_volume_balance(enabled).unwrap();assert_eq!(e.balance.gain_db,0.);
    }
}

#[test]
fn first_output_pcm_has_the_selected_360ra_gain_with_apple_alignment_enabled() {
    #[derive(Default)]
    struct Probe {
        first:std::sync::Mutex<Option<f64>>,
        frames:std::sync::atomic::AtomicU64,
    }
    impl AudioOutput for Probe {
        fn run(self:Arc<Self>,fifo:Arc<stereo_fifo::StereoFifo>,telemetry:Arc<RuntimeTelemetry>,_commands:Arc<render_command::RenderCommandQueue>) {
            let mut pcm=[0_f32;2048];
            while !telemetry.shutdown_requested.load(std::sync::atomic::Ordering::Acquire) {
                fifo.apply_flush_from_consumer();
                let n=fifo.pop_into_f32(&mut pcm,2);
                if n>0 {
                    if pcm[..n*2].iter().any(|v|v.abs()>1e-9) {
                        self.first.lock().unwrap().get_or_insert(telemetry.applied_program_gain_db());
                    }
                    self.frames.fetch_add(n as u64,std::sync::atomic::Ordering::Release);
                    telemetry.callback_consumed_sample_pos.fetch_add(n as u64,std::sync::atomic::Ordering::Release);
                } else {std::thread::sleep(Duration::from_millis(1));}
            }
        }
    }
    let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
    engine.load_hrtf(concat!(env!("CARGO_MANIFEST_DIR"),"/../../apps/web/public/hrtf/hrtf-set.json")).unwrap();
    engine.open_mpegh().unwrap();
    engine.set_volume_balance(true).unwrap();
    engine.set_apple_loudness(true).unwrap();
    let output=Arc::new(Probe::default());engine.start(output.clone()).unwrap();
    engine.feed(&[]).unwrap(); // Announce the native MPEG-H programme codec.
    for at in (0..48000*3).step_by(1024) {feed(&mut engine,at,0.4);}
    engine.finish().unwrap();
    let deadline=Instant::now()+Duration::from_secs(15);
    while output.first.lock().unwrap().is_none() && Instant::now()<deadline {std::thread::sleep(Duration::from_millis(5));}
    let first=output.first.lock().unwrap().expect("native renderer produced no audible PCM");
    let selected=engine.balance.gain_db;
    assert_eq!(selected,0.);
    assert!((engine.playback_status().source_normalization_gain_db+12.).abs()<0.001);
    assert!((first-selected).abs()<0.001,"first PCM used gain {first}, selected {selected}");
    assert!((engine.playback_status().rendered_program_gain_db-selected).abs()<0.001);
    engine.stop();
    eprintln!("FIRST_PCM_PROBE nativeMpegh=true hrtf=true balance=true appleAlignment=true selectedGainDb={selected:.6} firstRenderedGainDb={first:.6}");
}
