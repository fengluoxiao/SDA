//! Read an existing source loudness reference from bounded MP4 metadata.

#[derive(Clone, Copy)]
struct Atom<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

fn atoms(mut bytes: &[u8]) -> Option<Vec<Atom<'_>>> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        let size = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        let kind: [u8; 4] = bytes.get(4..8)?.try_into().ok()?;
        let (size, header) = if size == 1 {
            (usize::try_from(u64::from_be_bytes(bytes.get(8..16)?.try_into().ok()?)).ok()?, 16)
        } else if size == 0 {
            (bytes.len(), 8)
        } else {
            (size, 8)
        };
        if size < header || size > bytes.len() {
            return None;
        }
        result.push(Atom { kind, body: &bytes[header..size] });
        bytes = &bytes[size..];
    }
    Some(result)
}

fn child<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    atoms(bytes)?.into_iter().find(|atom| &atom.kind == kind).map(|atom| atom.body)
}

const ITUNES_REFERENCE_LOUDNESS_LUFS: f32 = -16.0;
const MIN_LOUDNESS_LUFS: f64 = -57.75;
const MAX_LOUDNESS_LUFS: f64 = 6.0;

fn representable_loudness(loudness: f64) -> Option<f64> {
    (loudness.is_finite() && (MIN_LOUDNESS_LUFS..=MAX_LOUDNESS_LUFS).contains(&loudness))
        .then_some(loudness)
}

pub fn from_moov(moov: &[u8]) -> Option<f64> {
    from_moov_for_codec(moov, None)
}

pub fn from_moov_for_codec(moov: &[u8], codec: Option<&str>) -> Option<f64> {
    let user_data = selected_audio_track(moov, codec).and_then(|track| child(track, b"udta"));
    from_track_metadata(user_data, metadata_entries(moov))
}

/// Parse a selected track's `udta` body and movie `ilst` body. Browser MP4Box
/// and native demux callers both pass only boxes already read from this source.
pub fn from_track_metadata(track_user_data: Option<&[u8]>, itunes_ilst: Option<&[u8]>) -> Option<f64> {
    track_user_data.and_then(track_user_data_loudness)
        .or_else(|| itunes_ilst.and_then(itunes_norm_from_ilst))
        .or_else(|| itunes_ilst.and_then(replay_gain_from_ilst))
}

fn selected_audio_track<'a>(moov: &'a [u8], codec: Option<&str>) -> Option<&'a [u8]> {
    let tracks = atoms(moov)?;
    let mut first_audio = None;
    let mut vivid = None;
    let requested: Option<&[&[u8; 4]]> = match codec {
        Some("ac3") => Some(&[b"ac-3"]),
        Some("eac3") => Some(&[b"ec-3"]),
        Some("ac4" | "ac-4") => Some(&[b"ac-4"]),
        Some("truehd" | "mlpa") => Some(&[b"mlpa"]),
        Some("av3a") => Some(&[b"av3a"]),
        Some("alac") => Some(&[b"alac"]),
        Some("mpegh" | "mha1" | "mhm1") => Some(&[b"mha1", b"mhm1"]),
        _ => None,
    };
    for track in tracks.iter().filter(|atom| atom.kind == *b"trak") {
        let Some(mdia) = child(track.body, b"mdia") else {
            continue;
        };
        let Some(hdlr) = child(mdia, b"hdlr") else {
            continue;
        };
        if hdlr.get(8..12) != Some(b"soun") {
            continue;
        }
        let kind = audio_codec(mdia);
        if let Some(requested) = requested {
            if kind.is_some_and(|kind| requested.iter().any(|requested| **requested == kind)) {
                return Some(track.body);
            }
            continue;
        }
        first_audio.get_or_insert(track.body);
        match kind {
            Some(kind) if kind == *b"mha1" || kind == *b"mhm1" => return Some(track.body),
            Some(kind) if kind == *b"av3a" && vivid.is_none() => vivid = Some(track.body),
            _ => {}
        }
    }
    vivid.or(first_audio)
}

fn audio_codec(mdia: &[u8]) -> Option<[u8; 4]> {
    let minf = child(mdia, b"minf")?;
    let stbl = child(minf, b"stbl")?;
    let stsd = child(stbl, b"stsd")?;
    atoms(stsd.get(8..)?)?.first().map(|atom| atom.kind)
}

fn track_user_data_loudness(udta: &[u8]) -> Option<f64> {
    let mut loudness = None;
    let entries = atoms(udta)?;
    for entry in entries {
        if entry.kind == *b"ludt" {
            let Some(children) = atoms(entry.body) else {
                continue;
            };
            for child in children.into_iter().filter(|atom| atom.kind == *b"tlou") {
                if let Some(value) = parse_tlou(child.body) {
                    loudness = Some(value);
                }
            }
        } else if entry.kind == *b"tlou" {
            if let Some(value) = parse_tlou(entry.body) {
                loudness = Some(value);
            }
        }
    }
    loudness
}

fn parse_tlou(payload: &[u8]) -> Option<f64> {
    let version = *payload.first()?;
    let mut offset = 4usize;
    let base_count = if version == 1 {
        let count = *payload.get(offset)?;
        offset += 1;
        usize::from(count & 0x3f)
    } else {
        1
    };
    let mut loudness = None;
    for _ in 0..base_count {
        if version >= 1 {
            offset = offset.checked_add(1)?;
        }
        let header = payload.get(offset..offset.checked_add(7)?)?;
        offset += 7;
        let measurement_count = usize::from(header[6]);
        for _ in 0..measurement_count {
            let record = payload.get(offset..offset.checked_add(3)?)?;
            offset += 3;
            if record[0] == 1 && record[2] & 0x0f == 3 {
                loudness = Some(f64::from(record[1]) / 4.0 - 57.75);
            }
        }
    }
    loudness
}

fn metadata_entries(moov: &[u8]) -> Option<&[u8]> {
    let user_data = child(moov, b"udta");
    let meta = user_data.and_then(|bytes| child(bytes, b"meta"))
        .or_else(|| child(moov, b"meta"))?;
    child(meta.get(4..)?, b"ilst")
}

fn itunes_norm_from_ilst(entries: &[u8]) -> Option<f64> {
    for entry in atoms(entries)? {
        if entry.kind != *b"----" {
            continue;
        }
        let field = |key| child(entry.body, key);
        if field(b"mean").and_then(|v| v.get(4..)) != Some(b"com.apple.iTunes".as_slice()) {
            continue;
        }
        let Some(name) = field(b"name").and_then(|v| v.get(4..)) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(b"iTunNORM") {
            continue;
        }
        let Some(data) = field(b"data").filter(|v| v.len() <= 256 && v.starts_with(&[0, 0, 0, 1]))
        else {
            continue;
        };
        let Some(text) = data.get(8..).and_then(|v| std::str::from_utf8(v).ok()) else {
            continue;
        };
        if let Some(loudness) = parse_itunes_norm(text).and_then(representable_loudness) {
            return Some(loudness);
        }
    }
    None
}

fn parse_itunes_norm(text: &str) -> Option<f64> {
    let text = text.trim_end_matches('\0').trim();
    let mut tokens = text.split_whitespace();
    let mut fields = [0_i32; 10];
    for field in &mut fields {
        let token = tokens.next()?;
        if token.len() != 8 {
            return None;
        }
        let bits = u32::from_str_radix(token, 16).ok()?;
        *field = bits as i32;
    }
    if tokens.next().is_some() {
        return None;
    }

    let max_power = fields[0].max(fields[1]) as f32;
    let max_peak = fields[2].max(fields[3]) as f32;
    if max_power <= 0.0 {
        return None;
    }
    let mut gain = f64::from(1000.0_f32 / max_power).sqrt() as f32;
    if max_peak > 0.0 && gain * max_peak >= 29200.0 {
        gain = 29200.0 / max_peak;
    }
    let raw_gain_db = (f64::from(gain).log10() as f32) * 20.0_f32;
    let rounded = f64::from((ITUNES_REFERENCE_LOUDNESS_LUFS - raw_gain_db) * 10.0_f32)
        .round_ties_even() as f32;
    let loudness = f64::from(rounded / 10.0_f32);
    loudness.is_finite().then_some(loudness)
}

fn replay_gain_from_ilst(entries: &[u8]) -> Option<f64> {
    let mut track = None;
    let mut programme = None;
    for entry in atoms(entries)? {
        if entry.kind != *b"----" {
            continue;
        }
        let field = |key| child(entry.body, key);
        if field(b"mean").and_then(|v| v.get(4..)) != Some(b"com.apple.iTunes".as_slice()) {
            continue;
        }
        let Some(name) = field(b"name").and_then(|v| v.get(4..)) else {
            continue;
        };
        let track_gain = name.eq_ignore_ascii_case(b"REPLAYGAIN_TRACK_GAIN");
        if !track_gain && !name.eq_ignore_ascii_case(b"REPLAYGAIN_REFERENCE_LOUDNESS") {
            continue;
        }
        let Some(data) = field(b"data").filter(|v| v.len() <= 256 && v.starts_with(&[0, 0, 0, 1]))
        else {
            continue;
        };
        let Some(text) = data.get(8..).and_then(|v| std::str::from_utf8(v).ok()) else {
            continue;
        };
        let Some((number, unit)) = text
            .trim_end_matches('\0')
            .trim()
            .rsplit_once(char::is_whitespace)
        else {
            continue;
        };
        let Ok(value) = number.trim().parse::<f64>() else {
            continue;
        };
        let (slot, lufs) = if track_gain && unit.eq_ignore_ascii_case("dB") {
            // ReplayGain 2 track gain is relative to -18 LUFS.
            (&mut track, -18.0 - value)
        } else if !track_gain && unit.eq_ignore_ascii_case("LUFS") {
            // A CICP ProgramLoudness value carried by some MP4 exporters.
            (&mut programme, value)
        } else {
            continue;
        };
        let Some(lufs) = representable_loudness(lufs) else {
            continue;
        };
        if slot.is_some_and(|v| v != lufs) {
            return None;
        }
        *slot = Some(lufs);
    }
    // An explicit LUFS programme reference is less ambiguous than converting
    // an unversioned track-gain tag from a presumed ReplayGain reference level.
    programme.or(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(&u32::try_from(8 + body.len()).unwrap().to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn joined(parts: &[Vec<u8>]) -> Vec<u8> {
        parts.iter().flatten().copied().collect()
    }

    fn freeform(name: &[u8], text: &[u8]) -> Vec<u8> {
        let mut namespace = vec![0; 4];
        namespace.extend_from_slice(b"com.apple.iTunes");
        let mut key = vec![0; 4];
        key.extend_from_slice(name);
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(text);
        let body = joined(&[
            atom(b"mean", &namespace),
            atom(b"name", &key),
            atom(b"data", &data),
        ]);
        atom(b"----", &body)
    }

    fn meta(entries: &[Vec<u8>]) -> Vec<u8> {
        let ilst = atom(b"ilst", &joined(entries));
        let mut body = vec![0; 4];
        body.extend_from_slice(&ilst);
        atom(b"meta", &body)
    }

    fn tlou(method_value: u8, version: u8) -> Vec<u8> {
        let mut payload = vec![version, 0, 0, 0];
        if version == 1 {
            payload.push(1);
            payload.push(0);
        }
        payload.extend_from_slice(&[0, 0, 0, 0, 0, 0, 1, 1, method_value, 3]);
        atom(b"tlou", &payload)
    }

    fn audio_track(udta: Option<Vec<u8>>) -> Vec<u8> {
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(b"soun");
        let mdia = atom(b"mdia", &atom(b"hdlr", &hdlr));
        let mut body = mdia;
        if let Some(udta) = udta {
            body.extend_from_slice(&udta);
        }
        atom(b"trak", &body)
    }

    fn coded_audio_track(codec: &[u8; 4], method_value: u8) -> Vec<u8> {
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend_from_slice(&atom(codec, &[]));
        let stbl = atom(b"stbl", &atom(b"stsd", &stsd));
        let minf = atom(b"minf", &stbl);
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(b"soun");
        let mdia = atom(b"mdia", &joined(&[atom(b"hdlr", &hdlr), minf]));
        let udta = atom(b"udta", &atom(b"ludt", &tlou(method_value, 0)));
        atom(b"trak", &joined(&[mdia, udta]))
    }

    fn moov(track: Option<Vec<u8>>, entries: &[Vec<u8>]) -> Vec<u8> {
        let mut body = Vec::new();
        if let Some(track) = track {
            body.extend_from_slice(&track);
        }
        if !entries.is_empty() {
            body.extend_from_slice(&atom(b"udta", &meta(entries)));
        }
        body
    }

    #[test]
    fn itunes_norm_uses_apple_710_reference_and_peak_guard() {
        let uncapped = parse_itunes_norm(
            " 00000C44 000003E8 0000A34B 000003E8 00000000 00000000 00000000 00000000 00000000 00000000",
        ).unwrap();
        assert!((uncapped - -11.0).abs() < 1e-5);

        let capped = parse_itunes_norm(
            " 000003E8 000003E8 000186A0 000186A0 00000000 00000000 00000000 00000000 00000000 00000000",
        ).unwrap();
        assert!((capped - -5.3).abs() < 1e-5);

        let reversed = parse_itunes_norm(
            " 000003E8 00000C44 000003E8 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000",
        ).unwrap();
        assert!((reversed - -11.0).abs() < 1e-5);

        let unrepresentable = parse_itunes_norm(
            " 00000001 00000001 7FFFFFFF 7FFFFFFF 00000000 00000000 00000000 00000000 00000000 00000000",
        ).unwrap();
        assert!((unrepresentable - 81.3).abs() < 1e-5);
    }

    #[test]
    fn malformed_itunes_norm_is_rejected() {
        for value in [
            " 00000C44 00000C44",
            " 00000C44 00000C44 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000 00000000",
            " 00000C44 00000C4G 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000",
            " 00000C44 000000000 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000",
            " 00000000 00000000 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000",
        ] {
            assert_eq!(parse_itunes_norm(value), None, "{value}");
        }
    }

    #[test]
    fn track_ludt_tlou_parses_v0_v1_and_rejects_truncated_boxes() {
        let track = audio_track(Some(atom(b"udta", &atom(b"ludt", &tlou(193, 0)))));
        assert_eq!(from_moov(&moov(Some(track), &[])), Some(-9.5));

        let track = audio_track(Some(atom(b"udta", &atom(b"ludt", &tlou(182, 1)))));
        assert_eq!(from_moov(&moov(Some(track), &[])), Some(-12.25));

        let truncated = atom(b"tlou", &[0, 0, 0, 0, 0, 0, 0]);
        let track = audio_track(Some(atom(b"udta", &atom(b"ludt", &truncated))));
        assert_eq!(from_moov(&moov(Some(track), &[])), None);
    }

    #[test]
    fn explicit_loudness_follows_selected_audio_track_priority() {
        let vivid = coded_audio_track(b"av3a", 193);
        let mpeg_h = coded_audio_track(b"mha1", 182);
        assert_eq!(from_moov(&joined(&[vivid, mpeg_h])), Some(-12.25));
    }

    #[test]
    fn requested_codec_selects_the_matching_audio_track() {
        let eac3 = coded_audio_track(b"ec-3", 193);
        let vivid = coded_audio_track(b"av3a", 182);
        let mixed = joined(&[eac3, vivid]);
        assert_eq!(from_moov_for_codec(&mixed, Some("eac3")), Some(-9.5));
        assert_eq!(from_moov_for_codec(&mixed, Some("av3a")), Some(-12.25));
        assert_eq!(from_moov_for_codec(&mixed, Some("alac")), None);
    }

    #[test]
    fn track_metadata_api_matches_moov_parser_and_keeps_track_priority() {
        let norm = freeform(
            b"iTunNORM",
            b" 00000C44 00000C44 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000",
        );
        let track = coded_audio_track(b"av3a", 193);
        let file = moov(Some(track), &[norm]);
        let selected = selected_audio_track(&file, Some("av3a")).unwrap();
        let track_user_data = child(selected, b"udta").unwrap();
        let ilst = metadata_entries(&file).unwrap();

        let parsed_from_moov = from_moov_for_codec(&file, Some("av3a"));
        assert_eq!(parsed_from_moov, Some(-9.5));
        assert_eq!(from_track_metadata(Some(track_user_data), Some(ilst)), parsed_from_moov);
        assert_eq!(from_track_metadata(None, Some(ilst)), Some(-11.0));
    }

    #[test]
    fn source_precedence_is_track_tlou_then_itunes_norm_then_explicit_lufs_before_gain() {
        let norm = freeform(b"iTunNORM", b" 00000C44 00000C44 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000");
        let track_gain = freeform(b"REPLAYGAIN_TRACK_GAIN", b"-6.00 dB\0");
        let reference = freeform(b"REPLAYGAIN_REFERENCE_LOUDNESS", b"-13.7 LUFS");

        let track = audio_track(Some(atom(b"udta", &atom(b"ludt", &tlou(193, 0)))));
        assert_eq!(
            from_moov(&moov(
                Some(track),
                &[norm.clone(), track_gain.clone(), reference.clone()]
            )),
            Some(-9.5)
        );

        let track = audio_track(None);
        assert_eq!(
            from_moov(&moov(
                Some(track),
                &[norm.clone(), track_gain.clone(), reference.clone()]
            )),
            Some(-11.0)
        );

        let malformed_norm = freeform(b"iTunNORM", b"not loudness metadata");
        let track = audio_track(None);
        assert_eq!(
            from_moov(&moov(
                Some(track),
                &[
                    malformed_norm.clone(),
                    track_gain.clone(),
                    reference.clone()
                ]
            )),
            Some(-13.7)
        );

        let track = audio_track(None);
        assert_eq!(
            from_moov(&moov(Some(track), &[malformed_norm, reference.clone()])),
            Some(-13.7)
        );
    }

    #[test]
    fn explicit_lufs_reference_wins_over_unversioned_track_gain() {
        let track_gain = freeform(b"replaygain_track_gain", b"-6.00 db\0");
        let reference = freeform(b"REPLAYGAIN_REFERENCE_LOUDNESS", b"-13.7 LUFS");
        assert_eq!(
            from_moov(&moov(
                Some(audio_track(None)),
                &[track_gain.clone(), reference.clone()]
            )),
            Some(-13.7)
        );
        assert_eq!(
            from_moov(&moov(Some(audio_track(None)), &[reference])),
            Some(-13.7)
        );

        let conflicting = freeform(b"REPLAYGAIN_TRACK_GAIN", b"-5.00 dB");
        assert_eq!(
            from_moov(&moov(Some(audio_track(None)), &[track_gain, conflicting.clone()])),
            None
        );
        assert_eq!(
            from_moov(&moov(
                Some(audio_track(None)),
                &[conflicting, freeform(b"REPLAYGAIN_REFERENCE_LOUDNESS", b"-13.7 LUFS")]
            )),
            Some(-13.7)
        );
    }
}
