//! Whole-programme 360RA audit without writing decoded PCM or changing the source.
use std::{fs::File,io::Read,path::Path,time::Instant};
use sda_native::{balance::{LoudnessMeter,VolumeBalance},mpegh::MpeghDecoder};

fn input(path:&Path)->Result<Box<dyn Read>,String>{
    Ok(match sda_native::mp4_extract::MhasFile::open(path)? {
        Some(file)=>Box::new(file),None=>Box::new(File::open(path).map_err(|e|e.to_string())?),
    })
}
fn measure(path:&Path,decoder:&mut MpeghDecoder)->Result<serde_json::Value,String>{
    let mut source=input(path)?;let mut bytes=[0;24576];
    let mut stereo=LoudnessMeter::new(48000);
    let mut scene=sda_core::scene_reference::SceneMeter::new();
    let mut old=VolumeBalance::default();old.enabled=true;
    let(mut samples,mut frames,mut sources,mut startup)=(0u64,0u64,0usize,None);
    loop {
        let n=source.read(&mut bytes).map_err(|e|e.to_string())?;if n==0{break;}
        decoder.push(&bytes[..n])?;
        while let Some((frame,reference))=decoder.next_frame_with_reference(){
            samples+=frame.channels[0].len()as u64;frames+=1;sources=sources.max(frame.channels.len());
            stereo.push(&reference);scene.push(&frame);
            let pending=old.measure(frame,Some(reference));
            if startup.is_none()&&(old.startup_measurement_ready()||samples>=7*48000){
                old.prime_av3a_startup(0,false);startup=Some(old.gain_db);
            }
            old.route(&pending);
        }
    }
    decoder.flush()?;
    Ok(serde_json::json!({"sampleFrames":samples,"frames":frames,"sourceChannels":sources,
        "seconds":samples as f64/48000.,"stereoReference":stereo.integrated(),
        "sourceScene714":scene.measurement(),"oldStartupGainDb":startup,
        "sourceNormalizationGainDb":decoder.source_gain_db()}))
}
fn main()->Result<(),String>{
    let path=std::env::args_os().nth(1).ok_or("input .mp4/.mhas required")?;
    let path=Path::new(&path);let started=Instant::now();
    let mut decoder=MpeghDecoder::new()?;
    let before=measure(path,&mut decoder)?;
    println!("{}",serde_json::json!({"stage":"before","measurement":before}));
    decoder.reset()?;decoder.begin_normalization()?;
    let mut source=input(path)?;let mut bytes=[0;24576];
    loop{let n=source.read(&mut bytes).map_err(|e|e.to_string())?;if n==0{break;}
        decoder.push(&bytes[..n])?;if decoder.next_frame().is_some(){return Err("analysis leaked source PCM".into());}}
    let calibrated=decoder.finish_normalization()?;
    let after=measure(path,&mut decoder)?;
    println!("{}",serde_json::json!({"stage":"complete","before":before,"after":after,
        "calibratedReference":calibrated,"elapsedSeconds":started.elapsed().as_secs_f64()}));
    Ok(())
}
