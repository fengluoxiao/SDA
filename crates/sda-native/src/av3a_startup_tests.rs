use super::*;
fn setup() -> MobileEngine {
    let mut engine = MobileEngine::new(EngineConfig::default(), None).unwrap();
    engine.pipeline = Some(RenderPipeline {
        commands: Arc::new(render_command::RenderCommandQueue::new(4096)),
        fifo: Arc::new(stereo_fifo::StereoFifo::new(4096)),
        telemetry: Arc::new(RuntimeTelemetry::default()),
    });
    engine.balance.enabled = true;
    engine
}
fn feed(engine: &mut MobileEngine, start: usize, count: usize, silent: bool) {
    feed_program(engine, start, count, silent, "av3a");
}
fn feed_program(engine: &mut MobileEngine, start: usize, count: usize, silent: bool, codec: &'static str) {
    let labels = [
        "L", "R", "C", "LFE", "Lb", "Rb", "Ls", "Rs", "Tfl", "Tfr", "Tbl", "Tbr",
    ]
    .map(String::from)
    .to_vec();
    let channels = (0..12)
        .map(|ch| {
            (start..start + count)
                .map(|i| {
                    if silent || ch == 3 {
                        0.0
                    } else {
                        0.12 * (i as f32 * (0.04 + ch as f32 * 0.007)).sin()
                    }
                })
                .collect()
        })
        .collect();
    let frame = FrameData { downmix_trims: vec![], reference_loudness: None, compatibility_bed: None,
        codec: "av3a",
        sample_rate: 48000,
        sample_pos: start as u64,
        channels,
        raw_bed_labels: labels.clone(),
        labels,
        events: vec![],
        object_channels: vec![],
        program_loudness: None,
        ramp_duration: 0,
    };
    let mut frame = frame;
    if codec != "av3a" {
        frame.codec = codec;
        frame.channels.truncate(2);
        for channel in &mut frame.channels {for sample in channel {*sample *= 5.0;}}
        frame.labels = vec!["L".into(), "R".into()];
        frame.raw_bed_labels = frame.labels.clone();
    }
    let frame = source_trim::measure(&mut engine.balance,frame,None);
    engine.pending.lock().unwrap().push_back(frame);
    engine.drain_pending_into_pipeline().unwrap();
}
#[test]
fn stereo_and_vivid_start_with_source_trim_without_waiting_for_measurement() {
    for codec in ["av3a","alac","aac","mp3","flac","pcm"] {for balance in [false,true] {
        let mut engine=setup();engine.balance.enabled=balance;
        feed_program(&mut engine,0,48000,false,codec);
        assert!(engine.startup.lock().unwrap().started,"{codec}");
        assert!(!engine.playback_status().preparing_audio,"{codec}");
        assert!(engine.pending.lock().unwrap().is_empty());
        assert_eq!(engine.balance.source_trim_gain_db,-12.);
        assert!(!engine.balance.startup_measurement_ready(),"first second must not require a complete reference");
        assert!(engine.pipeline.as_ref().unwrap().commands.pending_len_for_debug()>0);
    }}
}
#[test]
fn silent_stereo_and_vivid_start_without_an_analysis_pass() {
    for codec in ["av3a","alac","mp3"] {
        let mut engine=setup();feed_program(&mut engine,0,48000,true,codec);
        assert!(engine.startup.lock().unwrap().started);
        assert!(engine.pending.lock().unwrap().is_empty());assert_eq!(engine.balance.gain_db,0.);
    }
}
#[test]
fn short_stereo_and_vivid_eof_and_balance_toggles_do_not_stall() {
    for codec in ["av3a","alac","mp3"] {
        let mut engine=setup();feed_program(&mut engine,0,1024,false,codec);
        engine.set_volume_balance(false).unwrap();engine.set_volume_balance(true).unwrap();
        engine.finish().unwrap();assert!(engine.startup.lock().unwrap().started);
        assert!(engine.pending.lock().unwrap().is_empty());assert_eq!(engine.balance.source_trim_gain_db,-12.);
    }
}
