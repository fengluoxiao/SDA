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
    queue(engine,at,level);
    engine.drain_pending_into_pipeline().unwrap();
}
fn queue(engine:&mut MobileEngine,at:usize,level:f32) {
    let pcm:Vec<f32>=(at..at+1024).map(|i|level*(std::f32::consts::TAU*1000.*i as f32/48000.).sin()).collect();
    let frame=FrameData {codec:"mpegh",sample_rate:48000,sample_pos:at as u64,
        channels:vec![pcm.clone(),pcm.clone()],labels:vec!["L".into(),"R".into()],
        raw_bed_labels:vec!["L".into(),"R".into()],events:vec![],object_channels:vec![],
        reference_loudness:None,compatibility_bed:None,program_loudness:None,
        downmix_trims:vec![],ramp_duration:0};
    let pending=engine.balance.measure(frame,Some(vec![pcm.clone(),pcm]));
    engine.pending.lock().unwrap().push_back(pending);
}
#[test]
fn decoder_batch_size_cannot_extend_the_startup_measurement_into_later_music() {
    for intro in [0.,0.4] {
        let mut small=engine(true);let mut batch=engine(true);
        for at in (0..48000*3).step_by(1024) {
            let level=if at<48000 {intro} else {0.8};
            feed(&mut small,at,level);queue(&mut batch,at,level);
        }
        batch.drain_pending_into_pipeline().unwrap();
        assert!(batch.startup.lock().unwrap().started);
        assert_eq!(batch.balance.gain_db,small.balance.gain_db);
        assert_eq!(batch.balance.gain_db==0.,intro==0.);
    }
}
#[test]
fn balance_is_selected_before_first_pcm_and_stays_fixed_past_the_old_six_second_cut() {
    let mut engine=engine(true);let mut first_gain=None;
    for at in (0..48000*9).step_by(1024) {
        feed(&mut engine,at,if at<96000 {0.4} else {0.8});
        if at+1024<48000 {
            assert!(!engine.startup.lock().unwrap().started);
            assert!(engine.playback_status().preparing_audio);
            assert_eq!(engine.pipeline.as_ref().unwrap().commands.pending_len_for_debug(),0,
                "no audible PCM may precede startup calibration");
        } else {
            assert!(engine.startup.lock().unwrap().started);
            let gain=*first_gain.get_or_insert(engine.balance.gain_db);
            assert!(gain < -8.);
            assert_eq!(engine.balance.gain_db,gain,"a later section changed gain");
            assert!(!engine.playback_status().preparing_audio);
        }
    }
    assert_eq!(engine.balance.reference_policy(),balance::MPEGH_STARTUP_POLICY);
    assert!(engine.balance.complete_measurement().is_none());
}
#[test]
fn silence_has_a_one_second_bound_and_cannot_acquire_a_late_cut() {
    let mut engine=engine(true);
    for at in (0..48000*9).step_by(1024) {
        feed(&mut engine,at,if at<48000 {0.} else {0.8});
        if at+1024>=48000 {
            assert!(engine.startup.lock().unwrap().started);
            assert_eq!(engine.balance.gain_db,0.);
        }
    }
}
#[test]
fn short_eof_bypass_pause_and_seek_do_not_stall_or_recalibrate() {
    let mut short=engine(true);feed(&mut short,0,0.4);
    assert!(!short.startup.lock().unwrap().started);
    short.finish().unwrap();assert!(short.startup.lock().unwrap().started);
    assert_eq!(short.balance.gain_db,0.);
    feed(&mut short,1024,0.8);assert_eq!(short.balance.gain_db,0.);

    let mut bypass=engine(false);
    for at in (0..24576).step_by(1024) {feed(&mut bypass,at,0.4);}
    assert!(bypass.startup.lock().unwrap().started,"disabled balance must not add calibration delay");

    let mut paused=engine(true);paused.set_paused(true).unwrap();
    for at in (0..49152).step_by(1024) {feed(&mut paused,at,0.4);}
    assert!(!paused.startup.lock().unwrap().started);
    let gain=paused.balance.gain_db;assert!(gain < -8.);
    paused.set_paused(false).unwrap();assert!(paused.startup.lock().unwrap().started);
    paused.seek_stream(480000,480000).unwrap();
    for at in (480000..484096).step_by(1024) {feed(&mut paused,at,0.8);}
    assert!(paused.startup.lock().unwrap().started,"seek must retain the selected gain without a new measurement window");
    assert_eq!(paused.balance.gain_db,gain);
}
