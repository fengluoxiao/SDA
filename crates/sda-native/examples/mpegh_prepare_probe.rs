//! Measure import preparation and restoring the exact scalar result at playback.
use std::{io::Read,path::Path,time::Instant};
use sda_native::mpegh::{MpeghDecoder,NormalizationAnalysis,SourceNormalization};
fn main()->Result<(),String>{
 let argument=std::env::args_os().nth(1).ok_or("input MP4 required")?;let path=Path::new(&argument);
 let started=Instant::now();let mut analysis=NormalizationAnalysis::open(path,false)?;
 let reference=loop{let result=analysis.step()?;if result["done"]==true{break result["normalization"].clone();}};
 let prepared_seconds=started.elapsed().as_secs_f64();
 let scalar:SourceNormalization=serde_json::from_value(reference.clone()).map_err(|e|e.to_string())?;
 let restored=Instant::now();let mut decoder=MpeghDecoder::new()?;
 decoder.use_normalization(scalar)?;
 let mut input=sda_native::mp4_extract::MhasFile::open(path)?.ok_or("MP4 MPEG-H track missing")?;
 let mut bytes=[0;24576];
 let frame=loop{let count=input.read(&mut bytes).map_err(|e|e.to_string())?;if count==0{return Err("no source PCM".into());}
  decoder.push(&bytes[..count])?;if let Some(frame)=decoder.next_frame(){break frame;}};
 println!("{}",serde_json::json!({"preparationSeconds":prepared_seconds,"restoredFirstPcmSeconds":restored.elapsed().as_secs_f64(),
  "normalization":reference,"firstFrameSources":frame.channels.len(),"firstFrameSamplePos":frame.sample_pos}));
 Ok(())
}
