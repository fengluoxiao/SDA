//! Read existing track loudness from the MP4 metadata already loaded for demux.
use super::{atoms, child};

pub(super) fn from_moov(moov: &[u8]) -> Option<f64> {
    let user_data = child(moov, b"udta").ok().flatten();
    let meta = user_data.and_then(|b| child(b, b"meta").ok().flatten())
        .or_else(|| child(moov, b"meta").ok().flatten())?;
    let entries = child(meta.get(4..)?, b"ilst").ok()??;
    let mut track = None;
    let mut programme = None;
    for entry in atoms(entries).ok()? {
        if entry.kind != *b"----" { continue; }
        let field = |key| child(entry.body, key).ok().flatten();
        if field(b"mean").and_then(|v| v.get(4..)) != Some(b"com.apple.iTunes".as_slice()) { continue; }
        let Some(name) = field(b"name").and_then(|v| v.get(4..)) else { continue };
        let track_gain = name.eq_ignore_ascii_case(b"REPLAYGAIN_TRACK_GAIN");
        if !track_gain && !name.eq_ignore_ascii_case(b"REPLAYGAIN_REFERENCE_LOUDNESS") { continue; }
        let Some(data) = field(b"data").filter(|v| v.len() <= 256 && v.starts_with(&[0,0,0,1])) else { continue };
        let Some(text) = data.get(8..).and_then(|v| std::str::from_utf8(v).ok()) else { continue };
        let Some((number, unit)) = text.trim_end_matches('\0').trim().rsplit_once(char::is_whitespace) else { continue };
        let Ok(value) = number.trim().parse::<f64>() else { continue };
        let (slot, lufs) = if track_gain && unit.eq_ignore_ascii_case("dB") {
            // ReplayGain 2 track gain is relative to -18 LUFS.
            (&mut track, -18.0 - value)
        } else if !track_gain && unit.eq_ignore_ascii_case("LUFS") {
            // A CICP ProgramLoudness value carried by some MP4 exporters.
            (&mut programme, value)
        } else { continue };
        if !lufs.is_finite() || !(-57.75..=6.0).contains(&lufs) { continue; }
        if slot.is_some_and(|v| v != lufs) { return None; }
        *slot = Some(lufs);
    }
    track.or(programme)
}
