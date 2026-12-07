//! Independent host probe. PCM travels through stdout only; never a playback hook.
use std::io::{Read, Write};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 { return Err("INPUT.ec3 ACCESS_UNITS".into()); }
    let limit: usize = args[2].parse()?;
    if !(1..=1024).contains(&limit) { return Err("access units must be 1..1024".into()); }
    let mut file=std::fs::File::open(&args[1])?;
    let mut extractor=eac3::Extractor::default();let mut decoder=eac3::PcmDecoder::new();
    let mut bytes=[0;65536];let mut units=0;let mut labels=Vec::new();let mut rate=0;
    let mut channels=Vec::<Vec<f32>>::new();
    'read: loop {
        let n=file.read(&mut bytes)?;if n==0 {break;}extractor.push_bytes(&bytes[..n]);
        while let Some(frame)=extractor.next_frame().map_err(|e|format!("{e:?}"))? {
            let pcm=decoder.push_access_unit(frame.as_bytes())?.pcm;
            let mut order:Vec<_>=pcm.fullband_channel_order.iter().map(|v|format!("{v:?}")).collect();
            if pcm.lfe_channel.is_some(){order.push("LFE".into());}
            if units==0 {labels=order.clone();rate=pcm.sample_rate;channels.resize_with(order.len(),Vec::new);}
            if rate!=pcm.sample_rate||labels!=order{return Err("probe configuration changed".into());}
            for (out,source) in channels.iter_mut().zip(pcm.fullband_channels.iter().chain(pcm.lfe_channel.iter())) {
                out.extend_from_slice(source);
            }
            units+=1;if units==limit{break 'read;}
        }
    }
    if units!=limit{return Err("input ended before requested access units".into());}
    let frames=channels[0].len();assert!(channels.iter().all(|c|c.len()==frames));
    let info=serde_json::to_vec(&serde_json::json!({"sampleRate":rate,"channels":labels,"frames":frames,"accessUnits":units}))?;
    let mut out=std::io::BufWriter::new(std::io::stdout().lock());
    out.write_all(b"SDACORE1")?;out.write_all(&(info.len()as u64).to_le_bytes())?;out.write_all(&info)?;
    for channel in channels{for sample in channel{if !sample.is_finite(){return Err("nonfinite PCM".into());}out.write_all(&sample.to_le_bytes())?;}}
    out.flush()?;Ok(())
}
