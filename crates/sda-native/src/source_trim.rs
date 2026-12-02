//! Immediate playback trim. No scan, persisted reference, PCM cache or gain ramp.
use crate::balance::{self,Measurement,PendingFrame,VolumeBalance};
use sda_core::FrameData;
pub const GAIN_DB:f64=-12.0;
pub const GAIN:f32=0.251_188_64;
pub const POLICY:&str="fixed-stereo-and-av3a-source-trim-v1";
pub fn eligible(frame:&FrameData)->bool {
    frame.codec=="av3a" || (frame.codec!="mpegh" && frame.codec!="sdar"
        && (balance::stereo_master(frame)||crate::alac_pcm::is_upmixed(frame)))
}
pub fn samples(pcm:&mut[f32]) {for sample in pcm {*sample*=GAIN;}}
fn measurement(value:&mut Measurement) {
    value.integrated_lufs=value.integrated_lufs.map(|v|v+GAIN_DB);
    value.true_peak_dbtp=value.true_peak_dbtp.map(|v|v+GAIN_DB);
}
pub fn apply(frame:&mut FrameData,reference:Option<&mut Vec<Vec<f32>>>)->f64 {
    if !eligible(frame){return 0.;}
    for channel in &mut frame.channels {samples(channel);}
    if let Some(bed)=&mut frame.compatibility_bed {for channel in &mut bed.channels {samples(channel);}}
    if let Some(reference)=reference {for channel in reference {samples(channel);}}
    if let Some(reference)=&mut frame.reference_loudness {measurement(reference);}
    GAIN_DB
}
pub fn measure(balance:&mut VolumeBalance,mut frame:FrameData,mut reference:Option<Vec<Vec<f32>>>)->PendingFrame {
    balance.source_trim_gain_db=apply(&mut frame,reference.as_mut());
    balance.measure(frame,reference)
}
#[cfg(test)]
mod tests {
    use super::*;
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
            let pending=measure(&mut balance,original,Some(vec![vec![0.8,-0.6];2]));
            assert_eq!(pending.frame.channels[0],vec![0.8*GAIN,-0.6*GAIN]);
            assert_eq!(pending.frame.compatibility_bed.unwrap().channels[0],vec![0.4*GAIN,-0.3*GAIN]);
            assert_eq!(pending.frame.sample_pos,1024);assert_eq!(pending.frame.labels,labels);
            assert_eq!(pending.frame.reference_loudness.unwrap().integrated_lufs,Some(-18.));
            assert_eq!(balance.source_trim_gain_db,-12.);assert!(!balance::startup_program(&frame(codec,false)));
        }}
    }
    #[test]
    fn vivid_objects_trim_once_but_other_spatial_programmes_and_existing_360ra_do_not() {
        for (codec,spatial,expected) in [("av3a",true,GAIN),("eac3",true,1.),("mpegh",false,1.),("sdar",false,1.),("adm",false,1.)] {
            let mut f=frame(codec,spatial);let objects=f.object_channels.clone();let mut reference=vec![vec![0.5;2];2];
            apply(&mut f,Some(&mut reference));
            assert_eq!(f.channels[0][0],0.8*expected);assert_eq!(reference[0][0],0.5*expected);
            assert_eq!(serde_json::to_string(&f.object_channels).unwrap(),serde_json::to_string(&objects).unwrap());
        }
    }
}
