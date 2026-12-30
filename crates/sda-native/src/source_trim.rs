//! Immediate playback trim. No scan, persisted reference, PCM cache or gain ramp.
use crate::balance::{self,PendingFrame,VolumeBalance};
use sda_core::FrameData;
pub const GAIN_DB:f64=-12.0;
pub const GAIN:f32=0.251_188_64;
pub const POLICY:&str="fixed-stereo-and-av3a-source-trim-v1";
pub fn eligible(frame:&FrameData)->bool {
    frame.codec=="av3a" || (frame.codec!="mpegh" && frame.codec!="sdar"
        && (balance::stereo_master(frame)||crate::alac_pcm::is_upmixed(frame)))
}
pub fn samples(pcm:&mut[f32]) {for sample in pcm {*sample*=GAIN;}}
pub fn apply_with_apple_mode(frame:&mut FrameData,apple_loudness:bool)->f64 {
    // Apple Sound Check is the source-tag-derived track gain. Do not stack the
    // legacy fixed headroom on top of it, and do not attenuate an untagged file.
    if apple_loudness || !eligible(frame){return 0.;}
    for channel in &mut frame.channels {samples(channel);}
    if let Some(bed)=&mut frame.compatibility_bed {for channel in &mut bed.channels {samples(channel);}}
    GAIN_DB
}
pub fn apply(frame:&mut FrameData)->f64 { apply_with_apple_mode(frame,false) }
pub fn playback(balance:&mut VolumeBalance,frame:FrameData)->PendingFrame {
    let apple_loudness=balance.lock_source_apple_loudness();
    let mut pending=balance.prepare_playback(frame);
    balance.source_trim_gain_db=apply_with_apple_mode(&mut pending.frame,apple_loudness);
    pending
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::balance::Measurement;
    fn frame(codec:&'static str,spatial:bool)->FrameData {
        FrameData{codec,sample_rate:48000,sample_pos:1024,
            channels:vec![vec![0.8,-0.6];if spatial {12}else{2}],
            labels:if spatial {vec!["Obj_0".into();12]}else{vec!["L".into(),"R".into()]},
            raw_bed_labels:vec![],object_channels:if spatial {vec![sda_core::ObjectChannelDecl{id:0,channel:0}]}else{vec![]},
            events:vec![],reference_loudness:Some(Measurement{integrated_lufs:Some(-6.),true_peak_dbtp:Some(2.),blocks:12}),
            compatibility_bed:Some(sda_core::CompatibilityBed{channels:vec![vec![0.4,-0.3];2],labels:vec!["L".into(),"R".into()]}),
            downmix_trims:vec![],program_loudness:None,ramp_duration:0}
    }
    #[test]
    fn stereo_and_vivid_are_trimmed_before_optional_balance_without_changing_timeline_or_metadata() {
        for codec in ["alac","mp3-stereo-bed","aac","flac","pcm","av3a"] {for enabled in [false,true] {
            let mut balance=VolumeBalance::default();balance.enabled=enabled;
            let original=frame(codec,false);let labels=original.labels.clone();
            let channels=original.channels.clone();
            let pending=playback(&mut balance,original);
            assert_eq!(pending.frame.channels[0],channels[0].iter().map(|sample|sample*GAIN).collect::<Vec<_>>());
            assert_eq!(pending.frame.compatibility_bed.unwrap().channels[0],vec![0.4*GAIN,-0.3*GAIN]);
            assert_eq!(pending.frame.sample_pos,1024);assert_eq!(pending.frame.labels,labels);
            assert_eq!(pending.frame.reference_loudness.unwrap().integrated_lufs,Some(-6.));
            assert_eq!(balance.source_trim_gain_db,-12.);assert!(!balance::startup_program(&frame(codec,false)));
        }}
    }
    #[test]
    fn immediate_playback_preserves_an_explicit_complete_reference() {
        let mut balance=VolumeBalance::default();
        balance.enabled=true;
        let mut source=frame("ac4",false);
        source.reference_loudness=Some(Measurement {
            integrated_lufs:Some(-10.0),
            true_peak_dbtp:Some(-2.0),
            blocks:balance::MIN_BLOCKS,
        });
        let pending=playback(&mut balance,source);
        assert_eq!(pending.measurement.as_ref().and_then(|value|value.integrated_lufs),Some(-10.0));
        let commands=balance.route(&pending);
        assert_eq!(balance.gain_db,0.0,"fixed trim already puts this source below the normal target");
        assert!(commands.iter().any(|command|matches!(command,
            sda_native_renderer::Command::SetProgramGain{gain,at:Some(1024)}
                if *gain==1.0)));
    }
    #[test]
    fn normal_balance_only_attenuates_if_source_remains_above_target_after_fixed_trim() {
        let mut balance=VolumeBalance::default();
        balance.enabled=true;
        let mut source=frame("ac4",false);
        source.reference_loudness=Some(Measurement {
            integrated_lufs:Some(-5.0),
            true_peak_dbtp:Some(-2.0),
            blocks:balance::MIN_BLOCKS,
        });
        let pending=playback(&mut balance,source);
        let commands=balance.route(&pending);
        assert!((balance.gain_db+1.0).abs()<1e-9);
        assert!(commands.iter().any(|command|matches!(command,
            sda_native_renderer::Command::SetProgramGain{gain,at:Some(1024)}
                if (*gain-10_f32.powf(-1.0/20.0)).abs()<1e-6)));
    }
    #[test]
    fn vivid_trim_preserves_the_existing_bases_for_other_spatial_formats() {
        for (codec,spatial,expected) in [("av3a",true,GAIN),("ac3",true,1.),("eac3",true,1.),("ac4",true,1.),
            ("truehd",true,1.),("mlpa",true,1.),("mpegh",false,1.),("sdar",false,1.),("adm",false,1.)] {
            let mut f=frame(codec,spatial);let objects=f.object_channels.clone();
            apply(&mut f);
            assert_eq!(f.channels[0][0],0.8*expected);
            assert_eq!(serde_json::to_string(&f.object_channels).unwrap(),serde_json::to_string(&objects).unwrap());
        }
    }
    #[test]
    fn apple_alignment_bypasses_fixed_source_trim_for_tagged_and_untagged_programmes() {
        for codec in ["alac","mp3-stereo-bed","eac3","ac4","av3a"] {
            let original=frame(codec,codec=="av3a");
            let original_channels=original.channels.clone();
            let mut balance=VolumeBalance::default();balance.enabled=true;balance.set_apple_loudness(true);
            let pending=playback(&mut balance,original);
            assert_eq!(pending.frame.channels,original_channels,"{codec}");
            assert_eq!(balance.source_trim_gain_db,0.0,"{codec}");
        }
    }
    #[test]
    fn apple_alignment_is_balance_gated_and_fixed_for_the_source() {
        let original = frame("alac", false);
        let mut balance=VolumeBalance::default();
        balance.set_apple_loudness(true);
        let first=playback(&mut balance,original);
        assert_eq!(balance.source_trim_gain_db,GAIN_DB,"Apple preference alone must not bypass the legacy trim");
        assert!((first.frame.channels[0][0]-0.8*GAIN).abs()<1e-7);
        balance.enabled=true;
        balance.set_apple_loudness(false);
        let second=playback(&mut balance,frame("alac",false));
        assert_eq!(balance.source_trim_gain_db,GAIN_DB,"mid-source preference changes must not change trim mode");
        assert!((second.frame.channels[0][0]-0.8*GAIN).abs()<1e-7);

        balance.set_apple_loudness(true);
        balance.reset();
        assert!(balance.apple_loudness(),"reset must retain the user preference for the next source");
        balance.enabled=true;
        let next=playback(&mut balance,frame("alac",false));
        assert_eq!(balance.source_trim_gain_db,0.0,"Apple mode takes effect on the next source");
        assert_eq!(next.frame.channels[0],vec![0.8,-0.6]);
        balance.enabled=false;
        assert_eq!(balance.target_lufs(),f64::from(balance::APPLE_TARGET_LUFS),"the current source's target remains fixed");
    }
}
