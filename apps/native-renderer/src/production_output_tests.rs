//! Common output controls remain independent of source-group balance.
use super::*;
#[test]
fn apple_loudness_live_toggle_output_audit() {
    let fifo=stereo_fifo::StereoFifo::new(4096);let telemetry=RuntimeTelemetry::default();
    for codec in ["alac","eac3","mpegh"] {for amplitude in [0.003_f32,0.3,4.0] {
        let mut base=Engine::new(48000,2);let mut apple=Engine::new(48000,2);
        for e in [&mut base,&mut apple] {
            e.set_program_codec(codec.into());e.program_enabled=true;e.program_metadata_gain=0.5;e.set_program_target(0.5,true);
            declare_makeup_source(e,codec!="alac",if codec=="alac"{"FrontLeft"}else{""});
            e.output_active=true;e.paused=false;
        }
        let measure=|a:&mut Engine,b:&mut Engine| {
            let mut energy=[0_f64;2];let mut peaks=[0_f32;2];
            for i in 0..24000 {
                let x=amplitude*(i as f32*0.13).sin();
                a.advance_output_envelopes();b.advance_output_envelopes();
                let values=[a.process_final_output([x,-0.4*x]),b.process_final_output([x,-0.4*x])];
                if i>=6000 {for j in 0..2 {for sample in values[j] {energy[j]+=f64::from(sample).powi(2);peaks[j]=peaks[j].max(sample.abs());}}}
            }
            (10.*(energy[1]/energy[0]).log10(),peaks)
        };
        let _=measure(&mut base,&mut apple);
        protocol::apply_render_command(&mut apple,render_command::RenderCommand::Command(Command::SetAppleLoudness{enabled:true}),&fifo,&telemetry);
        let (delta,peak)=measure(&mut base,&mut apple);
        if amplitude<1. {assert!((delta-1.5).abs()<0.001,"live {codec} delta {delta}");}
        for e in [&mut base,&mut apple] {protocol::apply_render_command(e,render_command::RenderCommand::Command(Command::SetProgramEnabled{enabled:false}),&fifo,&telemetry);}
        let (disabled,_)=measure(&mut base,&mut apple);
        assert!(disabled.abs()<0.001,"disabled {codec} delta {disabled}");
        println!("APPLE_GAIN_AUDIT codec={codec} inputPeak={amplitude} enabledDeltaDb={delta:.6} balanceOffDeltaDb={disabled:.6} outputPeak={peak:?}");
    }}
}
#[test]
fn apple_loudness_adds_only_one_point_five_db_to_every_balanced_programme() {
    let fifo=stereo_fifo::StereoFifo::new(4096);let telemetry=RuntimeTelemetry::default();
    for codec in ["eac3","truehd","mlpa","mpegh","av3a","ac4","adm","alac","mp3","aac","flac","pcm","vorbis","dts","future-object-format"] {
        let immersive=["eac3","truehd","mlpa","mpegh","av3a","ac4","adm"].contains(&codec);
        let mut base=Engine::new(48000,2);let mut apple=Engine::new(48000,2);
        for e in [&mut base,&mut apple] {
            e.set_program_codec(codec.into());e.program_enabled=true;e.set_program_target(0.5,true);
            declare_makeup_source(e,immersive,if immersive{""}else{"FrontLeft"});
        }
        assert!(protocol::apply_render_command(&mut apple,render_command::RenderCommand::Command(Command::SetAppleLoudness{enabled:true}),&fifo,&telemetry));
        assert_eq!(apple.programme_output_makeup.target_db(),if immersive{3.3}else{1.5});
        let ratio=10_f32.powf(1.5/20.);
        for i in 0..2400 {let x=(i as f32*0.13).sin()*0.003;let a=base.process_final_output([x,-0.4*x]);let b=apple.process_final_output([x,-0.4*x]);
            for ear in 0..2 {assert!((a[ear]*ratio-b[ear]).abs()<2e-7,"{codec}: repeated/incorrect gain");}}
        // Disabled balance gates the option, but remembers it across transport resets.
        for balance in [false,true] {
            protocol::apply_render_command(&mut apple,render_command::RenderCommand::Command(Command::SetProgramEnabled{enabled:balance}),&fifo,&telemetry);
            assert_eq!(apple.programme_output_makeup.target_db(),if balance {if immersive{3.3}else{1.5}} else {0.});
        }
        apple.output_active=true;apple.paused=false;let before=apple.programme_output_makeup.gain();
        protocol::apply_render_command(&mut apple,render_command::RenderCommand::Command(Command::SetAppleLoudness{enabled:false}),&fifo,&telemetry);
        assert_eq!(apple.programme_output_makeup.gain(),before,"live switch must ramp");
        for _ in 0..960{apple.advance_output_envelopes();}
        assert!((apple.programme_output_makeup.gain()-10_f32.powf(if immersive{1.8/20.}else{0.})).abs()<1e-6);
    }
}
#[test]
fn generic_output_preserves_manual_and_program_volume_for_every_codec() {
    for codec in ["eac3", "mpegh", "av3a", "alac", "mp3", "mp3-stereo-bed", "adm", "future-object-format"] {
        for spatial in [false, true] {
            let mut full = Engine::new(48000, 2);
            let mut quiet = Engine::new(48000, 2);
            for e in [&mut full, &mut quiet] {
                e.set_spatial_enhancement(spatial).unwrap();
                e.set_program_codec(codec.into());
            }
            quiet.set_output_volume(0.5, true);
            quiet.set_master_preamp_db(-6.).unwrap();
            quiet.program_enabled = true;
            quiet.set_program_target(0.5, true);
            let calibration = if ["mpegh","ac4","adm"].contains(&codec) { 10f32.powf(1.8/20.) } else { 1.0 };
            let ratio = 0.25 * 10f32.powf(-6. / 20.) * 0.5 * calibration;
            for i in 0..96000 {
                let x = (i as f32 * 0.13).sin() * 0.003;
                let a = full.process_final_output([x, -0.4 * x]);
                let b = quiet.process_final_output([x, -0.4 * x]);
                for ear in 0..2 {
                    assert!(
                        (a[ear] * ratio - b[ear]).abs() < 2e-7,
                        "{codec}: user/program volume changed"
                    );
                }
            }
        }
    }
}
#[test]
fn quiet_output_keeps_programme_gain_without_unneeded_attenuation() {
    for volume_balance in [false, true] {
        let mut off = Engine::new(48000, 2);
        let mut on = Engine::new(48000, 2);
        off.set_spatial_enhancement(false).unwrap();
        on.set_spatial_enhancement(true).unwrap();
        for e in [&mut off, &mut on] {
            e.program_enabled = volume_balance;
            e.set_program_target(0.25, true);
        }
        for i in 0..144000 {
            let x = (i as f32 * 0.13).sin() * 0.003;
            assert_eq!(
                off.process_final_output([x, -x]),
                on.process_final_output([x, -x])
            );
        }
    }
}
#[test]
fn real_output_peak_guard_covers_manual_makeup_in_every_switch_state() {
    for spatial in [false, true] {
        let mut e = Engine::new(48000, 2);
        e.set_program_codec("adm".into());e.program_enabled=true;e.set_program_target(1.0,true);
        assert_eq!(e.programme_output_makeup.target_db(),1.8);
        e.set_spatial_enhancement(spatial).unwrap();
        e.set_master_preamp_db(12.).unwrap();
        for i in 0..96000 {
            let x = (i as f32 * 1.57 + 0.79).sin() * 0.8;
            let y = e.process_final_output([x, -0.7 * x]);
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 0.871));
            assert!((y[1] + 0.7 * y[0]).abs() < 2e-7);
        }
    }
}
#[test]
fn spatial_switch_does_not_reset_the_manual_master_preamp() {
    let mut e = Engine::new(48000, 2);
    e.set_master_preamp_db(-6.).unwrap();
    for enabled in [true, false, true] {
        e.set_spatial_enhancement(enabled).unwrap();
        assert_eq!(e.master_preamp.target_db(), -6.);
    }
}
#[test]
fn transport_reset_discards_auxiliary_meter_envelopes_and_peak_history() {
    let mut old = Engine::new(48000, 2);
    old.set_spatial_enhancement(true).unwrap();
    old.auxiliary_balance.set_enabled(true, true, 0);
    for i in 0..144000 {
        let mut r = auxiliary_balance::Reference::default();
        r.groups[0][0] = (i as f64 * 0.13).sin() * 0.03;
        r.groups[1][0] = (i as f64 * 0.17).sin() * 0.3;
        old.auxiliary_balance
            .mark_applied(i % convolution::DEFAULT_PARTITION);
        old.auxiliary_balance.observe(r, 1.);
        if (i + 1) % convolution::DEFAULT_PARTITION == 0 {
            old.auxiliary_balance.finish_block();
        }
        old.process_final_output([2., -2.]);
    }
    let virgin=Engine::new(48000,2).auxiliary_balance.levels();
    assert_ne!(old.auxiliary_balance.levels(),virgin,"fixture must populate real input meter history before reset");
    old.reset_session(96000);
    let mut fresh = Engine::new(48000, 2);
    fresh.set_spatial_enhancement(true).unwrap();
    assert_eq!(old.auxiliary_balance.maximum_attenuation_db, 0.);
    assert_eq!(old.auxiliary_balance.levels(),fresh.auxiliary_balance.levels());
    assert!(
        old.auxiliary_reference
            .iter()
            .all(|r| r.groups == [[0.; 4]; 2])
    );
    for i in 0..12000 {
        let x = (i as f32 * 0.07).sin() * 0.01;
        assert_eq!(
            old.process_final_output([x, -x]),
            fresh.process_final_output([x, -x])
        );
    }
}

#[test]
fn loud_processed_output_uses_the_shared_guard_for_both_volume_states() {
    for codec in ["eac3", "mpegh", "av3a", "ac4", "future-object-format"] {
        for volume in [false, true] {
            let mut e = Engine::new(48000, 2);
            e.set_spatial_enhancement(true).unwrap();
            e.set_program_codec(codec.into());
            e.program_enabled = volume;
            e.set_program_target(if volume { 0.25 } else { 1. }, true);
            let mut peak=0f32;
            for i in 0..48000 * 6 {
                let x = (i as f32 * std::f32::consts::TAU * 1000. / 48000.).sin() * 4.0;
                let y = e.process_final_output([x, -x * 0.7]);
                assert!((y[1] + y[0] * 0.7).abs() < 2e-7);
                assert!(y.iter().all(|v|v.is_finite()&&v.abs()<=0.8711));peak=peak.max(y[0].abs());
            }
            assert!(e.output_dynamics.enabled());
            assert!(peak>0.2,"peak protection must not mute {codec}/{volume}");
            assert_eq!(e.output_dynamics.gain_db(),0.0);
            assert_eq!(e.output_dynamics.maximum_attenuation_db,0.0,"final protection must not ride programme loudness");
            e.set_spatial_enhancement(false).unwrap();
            for _ in 0..48000 {
                e.process_final_output([0.001, -0.0007]);
            }
            assert!(e.output_dynamics.enabled(), "spatial-off must share the same final protection");
        }
    }
}

// The playback protocol, rather than a codec extension alone, establishes Atmos.
fn declare_makeup_source(e: &mut Engine, object: bool, label: &str) {
    let fifo = stereo_fifo::StereoFifo::new(4096);
    let telemetry = RuntimeTelemetry::default();
    assert!(protocol::apply_render_command(e, render_command::RenderCommand::Command(Command::AddSource {
        id: if object { "obj:12" } else { "bed:0" }.into(),
        bed_label: (!object).then(|| label.into()), at: None,
    }), &fifo, &telemetry));
}

#[test]
fn programme_makeup_obeys_format_volume_and_metadata_policy() {
    for codec in ["eac3", "ac4", "truehd", "mlpa", "ac3", "mpegh", "av3a", "alac", "mp3", "mp3-stereo-bed", "adm", "future-object-format"] {
        for volume in [false, true] {
            for spatial in [false, true] {
                for (object, label) in [(false, "FrontLeft"), (false, "Tfl"), (true, "")] {
                    let mut e = Engine::new(48000, 2);
                    e.set_spatial_enhancement(spatial).unwrap();
                    e.set_program_codec(codec.into());
                    e.program_enabled = volume;
                    e.set_program_target(0.5, true);
                    declare_makeup_source(&mut e, object, label);
                    let eligible = volume && (["mpegh","ac4","adm"].contains(&codec) || codec=="av3a" && object
                        || (["eac3", "truehd", "mlpa"].contains(&codec) && (object || label == "Tfl")));
                    assert_eq!(e.programme_output_makeup.target_db(), if eligible { 1.8 } else { 0.0 },
                        "{codec} volume={volume} spatial={spatial} object={object} label={label}");
                    assert_eq!(e.program_metadata_gain, 1.0, "makeup must not rewrite reference metadata");
                    assert_eq!(e.program_gain, if volume { 0.5 } else { 1.0 });
                }
            }
        }
    }
}

#[test]
fn programme_makeup_is_linked_and_leaves_unselected_codecs_bit_identical() {
    for codec in ["eac3", "ac4", "truehd", "mlpa", "mpegh", "av3a", "alac", "mp3", "mp3-stereo-bed", "adm"] {
        for spatial in [false, true] {
            let mut old = Engine::new(48000, 2);
            let mut new = Engine::new(48000, 2);
            for e in [&mut old, &mut new] {
                e.set_spatial_enhancement(spatial).unwrap();
                e.set_program_codec(codec.into());
                e.program_enabled = true;
                e.set_program_target(0.5, true);
            }
            declare_makeup_source(&mut new, true, "");
            // Reference bypasses only the selected format calibration.
            old.programme_output_makeup = Default::default();
            let expected = if ["eac3", "truehd", "mlpa", "mpegh", "av3a", "ac4", "adm"].contains(&codec) { 10f32.powf(1.8 / 20.) } else { 1.0 };
            for i in 0..24000 {
                let x = (i as f32 * 0.13).sin() * 0.003;
                let a = old.process_final_output([x, -0.4 * x]);
                let b = new.process_final_output([x, -0.4 * x]);
                for ear in 0..2 {
                    if expected == 1.0 { assert_eq!(a[ear], b[ear], "{codec} must stay bit-identical"); }
                    else { assert!((a[ear] * expected - b[ear]).abs() < 2e-7); }
                }
            }
        }
    }
}

#[test]
fn atmos_makeup_ramps_on_live_toggle_and_cannot_leak_into_the_next_programme() {
    let mut e = Engine::new(48000, 2);
    e.set_spatial_enhancement(true).unwrap();
    // Declarations may arrive before the codec announcement or balance setting.
    declare_makeup_source(&mut e, true, "");
    e.set_program_codec("eac3".into());
    e.output_active = true;
    e.paused = false;
    let fifo = stereo_fifo::StereoFifo::new(4096);
    let telemetry = RuntimeTelemetry::default();
    for enabled in [true, false, true] {
        let before = e.programme_output_makeup.gain();
        assert!(protocol::apply_render_command(&mut e,
            render_command::RenderCommand::Command(Command::SetProgramEnabled { enabled }), &fifo, &telemetry));
        assert_eq!(e.programme_output_makeup.gain(), before, "toggle must not step the gain");
        for _ in 0..960 {
            let previous = e.programme_output_makeup.gain();
            e.advance_output_envelopes();
            assert!((e.programme_output_makeup.gain() - previous).abs() <= (10f32.powf(1.8 / 20.) - 1.0) / 960.0 + 960.0 * f32::EPSILON);
        }
        let expected = if enabled { 10f32.powf(1.8 / 20.) } else { 1.0 };
        assert!((e.programme_output_makeup.gain() - expected).abs() < 1e-6);
    }
    let before = e.programme_output_makeup.gain();
    e.set_spatial_enhancement(false).unwrap();
    assert_eq!(e.programme_output_makeup.gain(), before);
    for _ in 0..960 { e.advance_output_envelopes(); }
    assert!((e.programme_output_makeup.gain()-10f32.powf(1.8/20.)).abs()<1e-6,
        "Atmos programme compensation belongs to volume balance in both spatial states");
    e.paused = true;
    e.set_spatial_enhancement(true).unwrap();
    assert_eq!(e.programme_output_makeup.target_db(), 1.8);
    e.sources.clear();
    e.refresh_programme_output_makeup(true);
    assert_eq!(e.programme_output_makeup.target_db(), 1.8, "silent object intervals retain programme identity");
    e.set_program_codec("alac".into());
    assert_eq!(e.programme_output_makeup.target_db(), 0.0, "stereo must not inherit immersive calibration");
    assert!(!e.dolby_spatial_programme_seen);
    e.set_program_codec("adm".into());
    assert_eq!(e.programme_output_makeup.target_db(), 1.8,"ADM retains the shared immersive calibration");
    e.set_program_codec("future-object-format".into());
    assert_eq!(e.programme_output_makeup.target_db(), 0.0);
    e.reset_session(0);
    assert_eq!(e.programme_output_makeup.gain(), 1.0);
    assert!(!e.dolby_spatial_programme_seen);
}

#[test]
fn atmos_makeup_keeps_peak_protection_without_live_loudness_ducking() {
    for spatial in [false, true] {
        let mut e = Engine::new(48000, 2);
        e.set_spatial_enhancement(spatial).unwrap();
        e.set_program_codec("eac3".into());
        e.program_enabled = true;
        e.set_program_target(1.0, true);
        declare_makeup_source(&mut e, true, "");
        let mut sum = 0f64;
        for i in 0..48000 * 6 {
            let x = (i as f32 * std::f32::consts::TAU * 1000. / 48000.).sin() * 0.9;
            let y = e.process_final_output([x, -0.7 * x]);
            assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 0.871));
            assert!((y[1] + y[0] * 0.7).abs() < 2e-7);
            if i >= 48000 * 5 { sum += y.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>(); }
        }
        // Programme normalization is upstream. The final path meters loudness
        // without riding it; the linked true-peak checks above still apply.
        assert!((sum / 96000.).sqrt() > 0.1, "fixed compensation was silently ducked");
        assert_eq!(e.output_dynamics.gain_db(), 0.0);
        assert_eq!(e.output_dynamics.maximum_attenuation_db, 0.0);
        assert_eq!(e.program_gain, 1.0);
        assert_eq!(e.programme_output_makeup.target_db(), 1.8);
    }
}

#[test]
fn spatial_toggle_keeps_the_same_loudness_reference_and_envelope() {
    let mut reference = Engine::new(48000,2);
    let mut switched = Engine::new(48000,2);
    for e in [&mut reference,&mut switched] {
        e.set_spatial_enhancement(true).unwrap();
        e.output_active=true;e.paused=false;
    }
    for i in 0..48000 * 4 {
        let x=(i as f32 * 0.13).sin()*0.5;
        let a=reference.process_final_output([x,-x*0.7]);
        let b=switched.process_final_output([x,-x*0.7]);
        assert_eq!(a,b);
    }
    assert_eq!(reference.output_dynamics.gain_db(),0.0,"fixed programme normalization has no final LUFS rider");
    for enabled in [false,true,false] {
        let before=switched.output_dynamics.gain_db();
        switched.set_spatial_enhancement(enabled).unwrap();
        assert_eq!(switched.output_dynamics.gain_db(),before,"spatial toggle restarted final control");
        assert!(switched.output_dynamics.enabled());
        for i in 0..48000 {
            let x=(i as f32 * 0.13).sin()*0.5;
            assert_eq!(reference.process_final_output([x,-x*0.7]),
                switched.process_final_output([x,-x*0.7]),
                "same final mix changed level merely because spatial control toggled");
        }
    }
}

#[test]
fn atmos_volume_compensation_is_identical_across_spatial_switch_states() {
    let mut reference=Engine::new(48000,2);
    let mut switched=Engine::new(48000,2);
    for e in [&mut reference,&mut switched] {
        e.set_spatial_enhancement(true).unwrap();
        e.set_program_codec("eac3".into());
        e.program_enabled=true;
        e.set_program_target(0.5,true);
        declare_makeup_source(e,true,"");
        e.output_active=true;e.paused=false;
    }
    for enabled in [true,false,true,false] {
        let gain=switched.programme_output_makeup.gain();
        switched.set_spatial_enhancement(enabled).unwrap();
        assert_eq!(switched.programme_output_makeup.gain(),gain);
        assert_eq!(switched.programme_output_makeup.target_db(),1.8);
        for i in 0..12000 {
            reference.advance_output_envelopes();
            switched.advance_output_envelopes();
            let x=(i as f32*0.13).sin()*0.02;
            assert_eq!(reference.process_final_output([x,-x*0.7]),
                switched.process_final_output([x,-x*0.7]),
                "spatial toggle changed the common Dolby programme compensation");
        }
    }
}

#[test]
fn programme_makeup_survives_supported_format_switches_and_clears_for_unselected_programmes() {
    let mut e=Engine::new(48000,2);
    e.set_spatial_enhancement(true).unwrap();
    e.program_enabled=true;
    e.set_program_codec("eac3".into());
    e.set_program_target(0.5,true);
    declare_makeup_source(&mut e,true,"");
    e.output_active=true;e.paused=false;
    for codec in ["mpegh","av3a","ac4","truehd","mlpa","eac3"] {
        let previous=e.programme_output_makeup.gain();
        e.set_program_codec(codec.into());
        assert_eq!(e.programme_output_makeup.target_db(),1.8,"{codec}");
        assert_eq!(e.programme_output_makeup.gain(),previous,"format change must not restart calibration");
        assert_eq!(e.sources.len(),1);
        assert_eq!(e.program_gain,0.5);
    }
    for codec in ["alac", "mp3", "mp3-stereo-bed", "pcm"] {
        e.set_program_codec("mpegh".into());
        for _ in 0..960 { e.advance_output_envelopes(); }
        let before = e.programme_output_makeup.gain();
        e.set_program_codec(codec.into());
        assert_eq!(e.programme_output_makeup.target_db(),0.0,"{codec}");
        assert_eq!(e.programme_output_makeup.gain(),before,"switching to stereo must ramp without a jump");
        for _ in 0..960 { e.advance_output_envelopes(); }
        assert_eq!(e.programme_output_makeup.gain(),1.0,"{codec}");
        assert_eq!(e.program_gain,0.5,"reference loudness balance must survive the codec switch");
        assert!(e.spatial_enhancement_enabled);
    }
}

#[test]
fn programme_balanced_output_recovers_after_loud_sections_for_all_selected_formats() {
    for codec in ["eac3", "mpegh", "av3a", "ac4"] {
        for spatial in [false, true] {
            let mut e = Engine::new(48000, 2);
            e.set_program_codec(codec.into());
            e.program_enabled = true;
            e.set_program_target(0.5, true);
            e.set_spatial_enhancement(spatial).unwrap();
            declare_makeup_source(&mut e, true, "");
            let mut quiet_energy = [0f64; 2];
            for (phase, seconds, amplitude) in [(0, 2, 0.01), (1, 4, 0.5), (2, 20, 0.01)] {
                for i in 0..seconds * 48000 {
                    e.advance_output_envelopes();
                    let x = (i as f32 * std::f32::consts::TAU * 1000. / 48000.).sin() * amplitude;
                    let y = e.process_final_output([x, -0.7 * x]);
                    assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 0.871));
                    if phase != 1 && i >= seconds * 48000 - 24000 {
                        quiet_energy[phase / 2] += f64::from(y[0]).powi(2);
                    }
                }
            }
            let delta = 10. * (quiet_energy[1] / quiet_energy[0]).log10();
            assert!(delta.abs() < 0.15, "{codec} spatial={spatial}: the same quiet section stayed {delta} dB quieter");
        }
    }
}
#[test]
fn programme_gain_handoff_keeps_protected_output_continuous_for_spatial_formats() {
    for codec in ["eac3", "mpegh", "av3a", "ac4"] {
        for spatial in [false, true] {
            let mut e = Engine::new(48000, 2);
            e.set_program_codec(codec.into());
            e.program_enabled = true;
            e.set_program_target(1., true);
            e.set_spatial_enhancement(spatial).unwrap();
            declare_makeup_source(&mut e, true, "");
            e.set_master_preamp_db(0.).unwrap();
            e.set_output_volume(1., true);
            e.output_active = true;
            e.paused = false;
            let mut reference = 0.;
            for i in 0..48000 * 8 {
                e.advance_output_envelopes();
                let x = 0.4 * (i as f32 * std::f32::consts::TAU * 1000. / 48000.).sin();
                let y = e.process_final_output([x,-0.7*x]);
                if i >= 48000 * 7 { reference += f64::from(y[0]).powi(2); }
            }
            reference /= 48000.;
            assert_eq!(e.output_dynamics.gain_db(),0.0);
            e.set_program_target(0.5, false);
            let mut worst = 0f64;
            for window in 0..40 {
                let mut power = 0.;
                for j in 0..4800 {
                    let i = window*4800+j;
                    e.advance_output_envelopes();
                    let x = 0.4 * (i as f32 * std::f32::consts::TAU * 1000. / 48000.).sin();
                    let y = e.process_final_output([x,-0.7*x]);
                    assert!(y.iter().all(|v|v.is_finite() && v.abs()<0.872));
                    power += f64::from(y[0]).powi(2);
                }
                worst = worst.min(10.*(power/4800./reference).log10());
            }
            assert!((worst-20f64*0.5f64.log10()).abs()<0.05,"{codec}, spatial={spatial}: a 0.5 programme target must produce exactly one -6.02 dB change, got {worst}");
            assert_eq!(e.output_dynamics.maximum_attenuation_db,0.0);
        }
    }
}


#[test]
fn stereo_and_immersive_formats_share_peak_protection_at_full_output() {
    fn render(codec:&str,balance:bool,binaural:bool)->Vec<[f32;2]> {
        let mut e=Engine::new(48000,2);
        e.set_binaural_enabled(binaural);e.set_spatial_enhancement(binaural).unwrap();
        e.set_program_codec(codec.into());declare_makeup_source(&mut e,true,"");
        e.program_enabled=balance;e.set_program_target(1.,true);e.set_output_volume(1.,true);
        assert_eq!(e.programme_output_makeup.target_db(),if balance && !["alac", "mp3", "mp3-stereo-bed"].contains(&codec) {1.8} else {0.});
        let ceiling=10f32.powf(true_peak_guard::CEILING_DB as f32/20.);
        let output:Vec<_>=(0..24000).map(|i| {
            let x=if i%3000<8 {2.5} else {(i as f32*0.51).sin()*1.2+(i as f32*0.013).sin()*0.2};
            let y=e.process_final_output([x,-x*0.43]);
            assert!(y.iter().all(|v|v.is_finite() && v.abs()<=ceiling+1e-7),"peak protection bypassed: {codec} balance={balance} binaural={binaural}: {y:?}");
            assert!((y[1]+y[0]*0.43).abs()<2e-7,"ears limited independently");
            y
        }).collect();
        assert!(output.iter().any(|v|v[0].abs()>0.4),"test accidentally muted output");
        assert_eq!(e.output_dynamics.maximum_attenuation_db,0.,"peak test introduced loudness ducking");
        output
    }
    for balance in [false,true] {for binaural in [false,true] {
        let stereo=render("alac",balance,binaural);
        let immersive=render("eac3",balance,binaural);
        for codec in ["mp3","mp3-stereo-bed","eac3","truehd","mlpa","mpegh","av3a","ac4"] {
            // Every format must obey the same ceiling; PCM equality applies
            // within formats using the same extra programme calibration.
            let expected=if balance && !["mp3", "mp3-stereo-bed"].contains(&codec) {&immersive} else {&stereo};
            let actual=render(codec,balance,binaural);
            assert!(actual.iter().zip(expected).all(|(a,b)|a==b),"final peak protection differs for {codec}");
        }
    }}
}

#[test]
fn adm_file_metadata_and_baked_programme_gain_match_live_exactly_once() {
    for db in [0.0_f32,-6.0] { for spatial in [false,true] {
        let mut live=Engine::new(48000,2);live.set_spatial_enhancement(spatial).unwrap();
        live.set_program_codec("adm".into());live.program_enabled=true;
        live.set_program_target(cinema::db(db),true);
        let mut owned=Engine::new(48000,2);
        owned.configure_authored_processing(authored::Processing {enabled:true,version:1,programme_handled:false,
            source_spatial_handled:false,spatial_presentation:spatial,programme_gain_db:db,makeup_db:1.8,
            ..Default::default()}).unwrap();
        let mut baked=Engine::new(48000,2);
        baked.configure_authored_processing(authored::Processing {enabled:true,version:1,programme_handled:true,
            source_spatial_handled:true,spatial_presentation:spatial,programme_gain_db:db,makeup_db:1.8,
            ..Default::default()}).unwrap();
        assert_eq!(owned.programme_output_makeup.target_db(),1.8);
        assert_eq!(baked.programme_output_makeup.target_db(),0.0);
        for i in 0..24000 {
            let x=(i as f32*0.13).sin()*0.003;let input=[x,-0.4*x];
            let a=live.process_final_output(input);let b=owned.process_final_output(input);
            let c=baked.process_final_output(input.map(|v|v*cinema::db(db+1.8)));
            for ear in 0..2 {assert!((a[ear]-b[ear]).abs()<3e-7,"metadata gain mismatch");
                assert!((a[ear]-c[ear]).abs()<3e-7,"already baked gain applied twice");}
        }
    }}
}
