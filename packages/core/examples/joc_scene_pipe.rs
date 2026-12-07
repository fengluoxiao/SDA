//! Bounded host investigation. Scene PCM leaves through stdout only.
use std::{collections::VecDeque, io::{Read, Write}};
use sda_core::{Pipeline, eac3_pipeline::Eac3Pipeline};

fn main() -> Result<(), String> {
    // Object decoder construction contains sizeable fixed QMF state. Match
    // the native decode-worker stack instead of Windows' small main stack.
    std::thread::Builder::new().stack_size(32*1024*1024)
        .spawn(|| run().map_err(|e|e.to_string())).map_err(|e|e.to_string())?
        .join().map_err(|_|"scene probe panicked".to_string())?
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 3 { return Err("INPUT.ec3 FRAME_LIMIT (1..250)".into()); }
    let limit: usize = args[2].parse()?;
    if !(1..=250).contains(&limit) { return Err("frame limit must be 1..250".into()); }
    let mut input = std::fs::File::open(&args[1])?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    out.write_all(b"SDASCENE1\n")?;
    let mut pipeline = Eac3Pipeline::new();
    let mut ready = VecDeque::new();
    let mut errors = Vec::new();
    let mut bytes = [0; 4096];
    let mut count = 0;
    'decode: loop {
        let size = input.read(&mut bytes)?;
        if size == 0 { break; }
        pipeline.push(&bytes[..size], &mut ready, &mut errors);
        if !errors.is_empty() { return Err(format!("decode errors: {errors:?}").into()); }
        while let Some(frame) = ready.pop_front() {
            frame.validate_source_count()?;
            let frames = frame.channels.first().ok_or("no PCM")?.len();
            if frame.sample_rate != 48000 || frame.channels.iter().any(|c| c.len() != frames)
                || !frame.labels.iter().any(|s| s.starts_with("Obj_")) {
                return Err("probe requires a stable 48 kHz JOC scene".into());
            }
            let metadata = serde_json::to_vec(&serde_json::json!({
                "start":frame.sample_pos,"sampleRate":frame.sample_rate,"labels":frame.labels,
                "events":frame.events,"objectChannels":frame.object_channels,
                "programLoudness":frame.program_loudness,"referenceLoudness":frame.reference_loudness
            }))?;
            out.write_all(&(metadata.len() as u32).to_le_bytes())?;
            out.write_all(&metadata)?;
            out.write_all(&(frame.channels.len() as u32).to_le_bytes())?;
            out.write_all(&(frames as u32).to_le_bytes())?;
            for channel in frame.channels {
                for value in channel {
                    if !value.is_finite() { return Err("nonfinite PCM".into()); }
                    out.write_all(&value.to_le_bytes())?;
                }
            }
            count += 1;
            if count == limit { break 'decode; }
        }
    }
    if count != limit { return Err("input ended before frame limit".into()); }
    out.flush()?;
    Ok(())
}
