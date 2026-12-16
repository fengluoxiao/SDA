//! Shared native parser and authoring library. No programme audio, device scan,
//! network fetch or content-dependent processing participates in this format.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, sync::Arc};

pub mod monitor;
pub use monitor::Settings as MonitorSettings;

pub const MAGIC: &[u8; 8] = b"SDAHPF\r\n";
pub const MAX_BYTES: usize = 262144;
pub const SAMPLE_RATE: u32 = 48000;
pub type Result<T> = std::result::Result<T, String>;

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub fn new_id() -> Result<String> {
    let mut id = [0_u8; 16];
    getrandom::getrandom(&mut id).map_err(|e| e.to_string())?;
    id[6] = (id[6] & 15) | 0x40;
    id[8] = (id[8] & 63) | 0x80;
    Ok(format_id(&id))
}
fn format_id(id: &[u8]) -> String {
    let h = hex(id);
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}
fn id_bytes(id: &str) -> Result<[u8; 16]> {
    if id.len() != 36 || [8, 13, 18, 23].iter().any(|&i| id.as_bytes()[i] != b'-') {
        return Err("invalid_metadata: profileId must be UUID v4".into());
    }
    let h = id.replace('-', "");
    if h.len() != 32 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("invalid_metadata: UUID".into());
    }
    let mut out = [0; 16];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).map_err(|_| "invalid_metadata: UUID")?;
    }
    if out[6] >> 4 != 4 || out[8] >> 6 != 2 {
        return Err("invalid_metadata: profileId must be UUID v4".into());
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Peaking,
    LowShelf,
    HighShelf,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Band {
    pub kind: Kind,
    pub frequency_hz: f64,
    pub q: f64,
    pub gain_db: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Document {
    pub profile_id: String,
    pub meta: Value,
    #[serde(default)]
    pub preamp_db: Option<f64>,
    pub bands: Vec<Band>,
    pub sources: Value,
    pub licenses: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorSettings>,
}
#[derive(Clone, Debug)]
pub struct Prepared {
    pub profile_id: String,
    pub file_sha256: String,
    pub coefficients: Vec<[f64; 5]>,
    pub gain: f64,
    pub preamp_db: f64,
    pub maximum_response_db: f64,
    pub monitor: Option<MonitorSettings>,
}
impl Prepared {
    pub fn identity() -> Arc<Self> {
        Arc::new(Self {
            profile_id: String::new(),
            file_sha256: String::new(),
            coefficients: vec![],
            gain: 1.0,
            preamp_db: 0.0,
            maximum_response_db: 0.0,
            monitor: None,
        })
    }
    pub fn response_db(&self, f: f64) -> f64 {
        20.0 * (magnitude(&self.coefficients, f) * self.gain).log10()
    }
}
#[derive(Clone, Debug)]
pub struct Profile {
    pub document: Document,
    pub prepared: Arc<Prepared>,
    pub bytes: Arc<[u8]>,
}
impl Profile {
    pub fn summary(&self) -> Value {
        json!({"id":self.prepared.file_sha256,"profileId":self.document.profile_id,
        "name":self.document.meta["name"],"meta":self.document.meta,"preampDb":self.prepared.preamp_db,
        "bands":self.document.bands,"sources":self.document.sources,"licenses":self.document.licenses,
        "maximumResponseDb":self.prepared.maximum_response_db,"monitor":self.document.monitor,"ready":true})
    }
    pub fn inspect(&self) -> Value {
        json!({"document":self.document,"summary":self.summary(),"response":(0..=160).map(|i| {
        let f=20.0*1000_f64.powf(i as f64/160.0);[f,self.prepared.response_db(f)]}).collect::<Vec<_>>()})
    }
}

// serde_json::Value alone accepts duplicate object keys. Reject them before
// interpreting any metadata or editor input, including nested objects.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("bounded JSON")
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Strict, E> {
                serde_json::Number::from_f64(v)
                    .map(|n| Strict(Value::Number(n)))
                    .ok_or_else(|| E::custom("nonfinite number"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_string<E: serde::de::Error>(
                self,
                v: String,
            ) -> std::result::Result<Strict, E> {
                Ok(Strict(v.into()))
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut values = Vec::new();
                while let Some(v) = a.next_element::<Strict>()? {
                    if values.len() >= 128 {
                        return Err(serde::de::Error::custom("array too large"));
                    }
                    values.push(v.0);
                }
                Ok(Strict(Value::Array(values)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut values = serde_json::Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if values.len() >= 128 || values.contains_key(&key) {
                        return Err(serde::de::Error::custom(
                            "duplicate key or oversized object",
                        ));
                    }
                    values.insert(key, a.next_value::<Strict>()?.0);
                }
                Ok(Strict(Value::Object(values)))
            }
        }
        d.deserialize_any(Visitor)
    }
}
pub fn strict_json(bytes: &[u8]) -> Result<Value> {
    if bytes.len() > MAX_BYTES {
        return Err("invalid_bounds: JSON length".into());
    }
    let value = serde_json::from_slice::<Strict>(bytes)
        .map_err(|e| format!("invalid_metadata: {e}"))?
        .0;
    fn depth(v: &Value, d: usize) -> bool {
        d <= 8
            && match v {
                Value::Array(a) => a.iter().all(|v| depth(v, d + 1)),
                Value::Object(o) => o.values().all(|v| depth(v, d + 1)),
                _ => true,
            }
    }
    if !depth(&value, 0) {
        return Err("invalid_metadata: nesting exceeds eight".into());
    }
    Ok(value)
}
pub fn document_from_json(bytes: &[u8]) -> Result<Document> {
    serde_json::from_value(strict_json(bytes)?).map_err(|e| format!("invalid_metadata: {e}"))
}
pub fn blank_document(name: &str) -> Result<Document> {
    Ok(Document {
        profile_id: new_id()?,
        meta: json!({"schema":"sdaheadphone.meta/1","name":name,"manufacturer":"","model":"","author":"Personal profile","creationKind":"manual","scope":"model","rendererSampleRate":48000,"stereoMode":"shared-coefficients","conditions":{"anc":"unspecified","vendorEq":"off","padsOrTips":"stock","connection":"unspecified","firmware":"unspecified"},"description":"User-authored fixed equalizer; no headphone measurement is claimed."}),
        preamp_db: None,
        monitor: None,
        bands: vec![],
        sources: json!({"schema":"sdaheadphone.sources/1","entries":[{"id":"author","kind":"manual","title":"User-authored equalizer"}]}),
        licenses: json!({"schema":"sdaheadphone.licenses/1","entries":[{"sourceIds":["author"],"license":"CC0-1.0","attribution":"Personal profile","text":"The author dedicates this original configuration to the public domain under CC0 1.0. No third-party measurement data is included.","url":"https://creativecommons.org/publicdomain/zero/1.0/"}]}),
    })
}
/// Import explicit parameter definitions; never infer a headphone model, shelf
/// slope, ear-specific routing or redistribution permission from a filename.
pub fn import_equalizer(bytes: &[u8], name: &str) -> Result<Document> {
    if bytes.len() > MAX_BYTES {
        return Err("invalid_bounds: equalizer text".into());
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "invalid_metadata: equalizer UTF-8")?
        .trim_start_matches('\u{feff}');
    let mut document = blank_document(name)?;
    let mut filters = 0;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        let words = line.split_whitespace().collect::<Vec<_>>();
        if words.first() == Some(&"Preamp:") {
            document.preamp_db = Some(
                words
                    .get(1)
                    .ok_or("missing preamp")?
                    .parse()
                    .map_err(|_| "invalid preamp")?,
            );
            continue;
        }
        if line.starts_with("Channel:") {
            return Err("unsupported equalizer: v1 requires shared left/right parameters".into());
        }
        if !line.starts_with("Filter ") {
            continue;
        }
        filters += 1;
        if words.get(2) == Some(&"OFF") {
            continue;
        }
        if words.get(2) != Some(&"ON") {
            return Err("invalid equalizer filter state".into());
        }
        let kind = match words.get(3).copied() {
            Some("PK") => Kind::Peaking,
            Some("LS") | Some("LSC") => Kind::LowShelf,
            Some("HS") | Some("HSC") => Kind::HighShelf,
            _ => {
                return Err(
                    "unsupported equalizer filter; use PK, LS/LSC or HS/HSC with explicit Q".into(),
                )
            }
        };
        let number = |key: &str| -> Result<f64> {
            let i = words
                .iter()
                .position(|v| *v == key)
                .ok_or_else(|| format!("missing equalizer {key}"))?;
            words
                .get(i + 1)
                .ok_or("missing equalizer value")?
                .parse()
                .map_err(|_| format!("invalid equalizer {key}"))
        };
        document.bands.push(Band {
            kind,
            frequency_hz: number("Fc")?,
            q: number("Q")?,
            gain_db: number("Gain")?,
        });
    }
    if filters == 0 {
        return Err("no supported equalizer filters found".into());
    }
    document.meta["creationKind"] = "published-eq".into();
    document.meta["description"]="User-supplied parameter EQ. Confirm the original measurement conditions and redistribution terms.".into();
    document.sources = json!({"schema":"sdaheadphone.sources/1","entries":[{"id":"equalizer","kind":"published-eq","title":name,"sha256":sha256(bytes),"notes":"User-supplied parameter text; no model or measurement identity is inferred."}]});
    document.licenses = json!({"schema":"sdaheadphone.licenses/1","entries":[{"sourceIds":["equalizer"],"license":"LicenseRef-User-Supplied","attribution":"User-supplied parameter file; original author must be recorded by the configuration editor.","text":"Redistribution rights were not inferred from the filename. Use personally unless the original source permits redistribution; preserve its required attribution and license when sharing."}]});
    encode(&document)?;
    Ok(document)
}
fn text<'a>(v: &'a Value, k: &str, max: usize, empty: bool) -> Result<&'a str> {
    let s = v
        .get(k)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("invalid_metadata: missing {k}"))?;
    if s.len() > max || (!empty && s.trim().is_empty()) || s.contains('\0') {
        return Err(format!("invalid_metadata: {k}"));
    }
    Ok(s)
}
fn metadata(d: &Document) -> Result<()> {
    if let Some(m) = &d.monitor {
        m.validate()?;
    }
    let m = &d.meta;
    if text(m, "schema", 64, false)? != "sdaheadphone.meta/1"
        || m["rendererSampleRate"] != SAMPLE_RATE
        || m["stereoMode"] != "shared-coefficients"
    {
        return Err("unsupported_version: metadata semantics".into());
    }
    for (key, n, empty) in [
        ("name", 128, false),
        ("manufacturer", 128, true),
        ("model", 128, true),
        ("author", 256, false),
        ("description", 4096, true),
    ] {
        text(m, key, n, empty)?;
    }
    if !["measurement-derived", "published-eq", "manual"].contains(&text(
        m,
        "creationKind",
        64,
        false,
    )?) || !["model", "individual"].contains(&text(m, "scope", 64, false)?)
    {
        return Err("invalid_metadata: creationKind/scope".into());
    }
    for key in ["anc", "vendorEq", "padsOrTips", "connection", "firmware"] {
        text(&m["conditions"], key, 256, false)?;
    }
    if serde_json::to_vec(m).map_err(|e| e.to_string())?.len() > 16384 {
        return Err("invalid_bounds: META".into());
    }
    if d.sources["schema"] != "sdaheadphone.sources/1"
        || d.licenses["schema"] != "sdaheadphone.licenses/1"
    {
        return Err("invalid_metadata: source/license schema".into());
    }
    let sources = d.sources["entries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 16)
        .ok_or("invalid_metadata: sources")?;
    let licenses = d.licenses["entries"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 16)
        .ok_or("invalid_metadata: licenses")?;
    let mut ids = HashSet::new();
    let mut manual = false;
    let mut measured = false;
    let mut published = false;
    for source in sources {
        if !source.is_object() {
            return Err("invalid_metadata: source object".into());
        }
        let id = text(source, "id", 4096, false)?;
        if !ids.insert(id) {
            return Err("invalid_metadata: duplicate source ID".into());
        }
        text(source, "title", 4096, false)?;
        let kind = text(source, "kind", 64, false)?;
        manual |= kind == "manual";
        measured |= kind == "measurement";
        published |= kind == "published-eq";
        if !["manual", "published-eq", "measurement"].contains(&kind) {
            return Err("invalid_metadata: source kind".into());
        }
        for (key, value) in source.as_object().unwrap() {
            if value.as_str().is_none_or(|s| s.len() > 4096) {
                return Err(format!("invalid_metadata: source {key}"));
            }
        }
        if let Some(hash) = source.get("sha256") {
            if hash
                .as_str()
                .is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err("invalid_metadata: source SHA-256".into());
            }
        }
    }
    if m["creationKind"] == "manual" && !manual {
        return Err("invalid_metadata: manual source required".into());
    }
    if (m["creationKind"] == "measurement-derived" && !measured)
        || (m["creationKind"] == "published-eq" && !published)
    {
        return Err("invalid_metadata: claimed creation kind has no matching source".into());
    }
    let mut covered = HashSet::new();
    for license in licenses {
        for (key, n, empty) in [
            ("license", 4096, false),
            ("attribution", 4096, false),
            ("text", 49152, false),
        ] {
            text(license, key, n, empty)?;
        }
        if let Some(url) = license.get("url") {
            if url.as_str().is_none_or(|s| s.len() > 4096) {
                return Err("invalid_metadata: license URL".into());
            }
        }
        let refs = license["sourceIds"]
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= 16)
            .ok_or("invalid_metadata: sourceIds")?;
        for reference in refs {
            let id = reference.as_str().ok_or("invalid_metadata: sourceId")?;
            if !ids.contains(id) {
                return Err("invalid_metadata: unknown license source".into());
            }
            covered.insert(id);
        }
    }
    if covered.len() != ids.len() {
        return Err("invalid_metadata: all sources require license attribution".into());
    }
    for value in [&d.sources, &d.licenses] {
        if serde_json::to_vec(value).map_err(|e| e.to_string())?.len() > 65536 {
            return Err("invalid_bounds: source/license block".into());
        }
    }
    Ok(())
}

pub fn coefficients(b: &Band) -> Result<[f64; 5]> {
    if !b.frequency_hz.is_finite()
        || !(20.0..=20000.0).contains(&b.frequency_hz)
        || !b.q.is_finite()
        || !(0.1..=10.0).contains(&b.q)
        || !b.gain_db.is_finite()
        || !(-18.0..=12.0).contains(&b.gain_db)
    {
        return Err("invalid_dsp: band range".into());
    }
    let a = 10_f64.powf(b.gain_db / 40.0);
    let w = std::f64::consts::TAU * b.frequency_hz / f64::from(SAMPLE_RATE);
    let c = w.cos();
    let alpha = w.sin() / (2.0 * b.q);
    let beta = 2.0 * a.sqrt() * alpha;
    let [b0, b1, b2, a0, a1, a2] = match b.kind {
        Kind::Peaking => [
            1.0 + alpha * a,
            -2.0 * c,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * c,
            1.0 - alpha / a,
        ],
        Kind::LowShelf => [
            a * ((a + 1.0) - (a - 1.0) * c + beta),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - beta),
            (a + 1.0) + (a - 1.0) * c + beta,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - beta,
        ],
        Kind::HighShelf => [
            a * ((a + 1.0) + (a - 1.0) * c + beta),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - beta),
            (a + 1.0) - (a - 1.0) * c + beta,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - beta,
        ],
    };
    let out = [b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0];
    if !out.iter().all(|v| v.is_finite()) {
        return Err("invalid_dsp: coefficients".into());
    }
    let disc = out[3] * out[3] - 4.0 * out[4];
    let radius = if disc < 0.0 {
        out[4].sqrt()
    } else {
        ((-out[3] + disc.sqrt()) * 0.5)
            .abs()
            .max(((-out[3] - disc.sqrt()) * 0.5).abs())
    };
    if !radius.is_finite() || radius >= 1.0 - 1e-12 {
        return Err("unstable_filter".into());
    }
    Ok(out)
}
fn magnitude(sections: &[[f64; 5]], f: f64) -> f64 {
    let w = std::f64::consts::TAU * f / f64::from(SAMPLE_RATE);
    let (c, s) = (w.cos(), w.sin());
    let (c2, s2) = (c * c - s * s, 2.0 * c * s);
    sections.iter().fold(1.0, |h, &[b0, b1, b2, a1, a2]| {
        h * (((b0 + b1 * c + b2 * c2).powi(2) + (b1 * s + b2 * s2).powi(2))
            / ((1.0 + a1 * c + a2 * c2).powi(2) + (a1 * s + a2 * s2).powi(2)))
        .sqrt()
    })
}
fn maximum(sections: &[[f64; 5]], bands: &[Band]) -> Result<f64> {
    let mut maximum = 0.0_f64;
    for f in (0..=16384)
        .map(|k| f64::from(k) * 24000.0 / 16384.0)
        .chain((0..=16384).map(|k| 20.0 * 1000_f64.powf(f64::from(k) / 16384.0)))
        .chain(bands.iter().map(|b| b.frequency_hz))
    {
        let gain = magnitude(sections, f);
        if !gain.is_finite() || gain <= 0.0 {
            return Err("invalid_dsp: response".into());
        }
        maximum = maximum.max(gain);
    }
    Ok(20.0 * maximum.log10())
}
fn prepare(d: &Document, hash: String) -> Result<Prepared> {
    if d.bands.len() > 32 {
        return Err("invalid_dsp: more than 32 bands".into());
    }
    let coeff = d
        .bands
        .iter()
        .map(coefficients)
        .collect::<Result<Vec<_>>>()?;
    let peak = maximum(&coeff, &d.bands)?;
    let preamp = d.preamp_db.unwrap_or_else(|| (-peak - 0.5).min(0.0));
    if !preamp.is_finite() || !(-30.0..=0.0).contains(&preamp) {
        return Err("invalid_dsp: preamp must be -30..0 dB".into());
    }
    if peak + preamp > 0.01 {
        return Err(format!(
            "headroom_exceeded: {:.3} dB; reduce the desktop preamp",
            peak + preamp
        ));
    }
    Ok(Prepared {
        profile_id: d.profile_id.clone(),
        file_sha256: hash,
        coefficients: coeff,
        gain: 10_f64.powf(preamp / 20.0),
        preamp_db: preamp,
        maximum_response_db: peak + preamp,
        monitor: d.monitor.clone(),
    })
}
fn align(n: usize) -> usize {
    (n + 7) & !7
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(&bytes[..56]);
    h.update([0_u8; 32]);
    h.update(&bytes[88..]);
    h.finalize().into()
}
fn u16_at(b: &[u8], n: usize) -> u16 {
    u16::from_le_bytes(b[n..n + 2].try_into().unwrap())
}
fn u32_at(b: &[u8], n: usize) -> u32 {
    u32::from_le_bytes(b[n..n + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], n: usize) -> u64 {
    u64::from_le_bytes(b[n..n + 8].try_into().unwrap())
}
fn f64_at(b: &[u8], n: usize) -> f64 {
    f64::from_le_bytes(b[n..n + 8].try_into().unwrap())
}

pub fn encode(d: &Document) -> Result<Vec<u8>> {
    metadata(d)?;
    let id = id_bytes(&d.profile_id)?;
    let prepared = prepare(d, String::new())?;
    let mut peq = Vec::new();
    peq.extend(1_u16.to_le_bytes());
    peq.extend(0_u16.to_le_bytes());
    peq.extend((d.bands.len() as u32).to_le_bytes());
    peq.extend(prepared.preamp_db.to_le_bytes());
    for b in &d.bands {
        peq.extend(
            (match b.kind {
                Kind::Peaking => 0_u16,
                Kind::LowShelf => 1,
                Kind::HighShelf => 2,
            })
            .to_le_bytes(),
        );
        peq.extend([0_u8; 6]);
        peq.extend(b.frequency_hz.to_le_bytes());
        peq.extend(b.q.to_le_bytes());
        peq.extend(b.gain_db.to_le_bytes());
    }
    let mut chunks = vec![
        (*b"META", serde_json::to_vec(&d.meta).unwrap()),
        (*b"PEQP", peq),
        (*b"SRCS", serde_json::to_vec(&d.sources).unwrap()),
        (*b"LCNS", serde_json::to_vec(&d.licenses).unwrap()),
    ];
    if let Some(m) = &d.monitor {
        chunks.push((*b"MONI", serde_json::to_vec(m).map_err(|e| e.to_string())?));
    }
    let mut bytes = vec![0_u8; 96 + chunks.len() * 32];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..10].copy_from_slice(&1_u16.to_le_bytes());
    bytes[10..12].copy_from_slice(&(if d.monitor.is_some() { 1_u16 } else { 0 }).to_le_bytes());
    bytes[12..16].copy_from_slice(&96_u32.to_le_bytes());
    bytes[24..32].copy_from_slice(&96_u64.to_le_bytes());
    bytes[32..36].copy_from_slice(&(chunks.len() as u32).to_le_bytes());
    bytes[40..56].copy_from_slice(&id);
    for (i, (kind, payload)) in chunks.iter().enumerate() {
        let at = 96 + i * 32;
        let offset = bytes.len();
        bytes[at..at + 4].copy_from_slice(kind);
        bytes[at + 4..at + 8].copy_from_slice(&1_u32.to_le_bytes());
        bytes[at + 8..at + 16].copy_from_slice(&(offset as u64).to_le_bytes());
        bytes[at + 16..at + 24].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        if kind == b"PEQP" {
            bytes[at + 24..at + 28].copy_from_slice(&(d.bands.len() as u32).to_le_bytes());
        }
        bytes.extend(payload);
        bytes.resize(align(bytes.len()), 0);
    }
    let len = bytes.len() as u64;
    bytes[16..24].copy_from_slice(&len.to_le_bytes());
    let hash = digest(&bytes);
    bytes[56..88].copy_from_slice(&hash);
    // Apply exactly the reader's constraints, including JSON nesting/limits.
    decode(&bytes)?;
    Ok(bytes)
}
pub fn decode(bytes: &[u8]) -> Result<Profile> {
    if bytes.len() < 96 || bytes.len() > MAX_BYTES {
        return Err("invalid_bounds: file size".into());
    }
    if &bytes[..8] != MAGIC {
        return Err("invalid_magic".into());
    }
    let minor = u16_at(bytes, 10);
    if u16_at(bytes, 8) != 1 || minor > 1 {
        return Err("unsupported_version".into());
    }
    if u32_at(bytes, 12) != 96
        || u64_at(bytes, 16) != bytes.len() as u64
        || u64_at(bytes, 24) != 96
        || u32_at(bytes, 36) != 0
        || u64_at(bytes, 88) != 0
    {
        return Err("invalid_bounds: header".into());
    }
    let count = u32_at(bytes, 32) as usize;
    if !(4..=16).contains(&count) || bytes.len() < 96 + count * 32 {
        return Err("invalid_bounds: directory count".into());
    }
    if bytes[56..88] != digest(bytes) {
        return Err("digest_mismatch".into());
    }
    let profile_id = format_id(&bytes[40..56]);
    id_bytes(&profile_id)?;
    let mut expected = 96 + count * 32;
    let mut parts = Vec::new();
    let mut seen = HashSet::new();
    let mut previous = None;
    let mut monitor = None;
    for i in 0..count {
        let at = 96 + i * 32;
        let kind: &[u8] = &bytes[at..at + 4];
        let flags = u32_at(bytes, at + 4);
        let offset = u64_at(bytes, at + 8);
        let length = u64_at(bytes, at + 16);
        let elements = u32_at(bytes, at + 24);
        if !kind
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            || !seen.insert(kind)
            || flags & !1 != 0
            || u32_at(bytes, at + 28) != 0
            || offset != expected as u64
            || length > MAX_BYTES as u64
        {
            return Err("invalid_bounds: directory entry".into());
        }
        let end = offset
            .checked_add(length)
            .filter(|&n| n <= bytes.len() as u64)
            .ok_or("invalid_bounds: chunk")? as usize;
        let next = align(end);
        if next > bytes.len() || bytes[end..next].iter().any(|&b| b != 0) {
            return Err("invalid_bounds: padding".into());
        }
        let known = [b"META".as_slice(), b"PEQP", b"SRCS", b"LCNS"];
        if i < 4 {
            if kind != known[i] || flags != 1 {
                return Err("unsupported_chunk: required block order".into());
            }
        } else if i == 4 && kind == b"MONI" && minor == 1 {
            if flags != 1 || length > 16384 {
                return Err("invalid_bounds: required MONI".into());
            }
            monitor = Some(
                serde_json::from_value::<MonitorSettings>(strict_json(
                    &bytes[offset as usize..end],
                )?)
                .map_err(|e| format!("invalid_monitor: {e}"))?,
            );
        } else {
            if flags == 1 || kind == b"MONI" {
                return Err("unsupported_chunk".into());
            }
            if previous.is_some_and(|p: &[u8]| p >= kind) {
                return Err("invalid_bounds: optional block order".into());
            }
            previous = Some(kind);
        }
        if kind != b"PEQP" && elements != 0 {
            return Err("invalid_bounds: elementCount".into());
        }
        if i < 4 {
            parts.push((&bytes[offset as usize..end], elements));
        }
        expected = next;
    }
    if (minor == 1) != monitor.is_some() {
        return Err("invalid_bounds: missing MONI".into());
    }
    if expected != bytes.len() {
        return Err("invalid_bounds: trailing bytes".into());
    }
    if parts[0].0.len() > 16384 || parts[2].0.len() > 65536 || parts[3].0.len() > 65536 {
        return Err("invalid_bounds: JSON block".into());
    }
    let peq = parts[1].0;
    if peq.len() < 16 || u16_at(peq, 0) != 1 || u16_at(peq, 2) != 0 {
        return Err("unsupported_version: PEQP".into());
    }
    let count = u32_at(peq, 4) as usize;
    if count > 32 || parts[1].1 as usize != count || peq.len() != 16 + 32 * count {
        return Err("invalid_bounds: PEQP bands".into());
    }
    let mut bands = Vec::with_capacity(count);
    for i in 0..count {
        let at = 16 + i * 32;
        let kind = match u16_at(peq, at) {
            0 => Kind::Peaking,
            1 => Kind::LowShelf,
            2 => Kind::HighShelf,
            _ => return Err("unsupported_version: filter kind".into()),
        };
        if u16_at(peq, at + 2) != 0 || u32_at(peq, at + 4) != 0 {
            return Err("invalid_dsp: reserved band fields".into());
        }
        bands.push(Band {
            kind,
            frequency_hz: f64_at(peq, at + 8),
            q: f64_at(peq, at + 16),
            gain_db: f64_at(peq, at + 24),
        });
    }
    let document = Document {
        profile_id,
        meta: strict_json(parts[0].0)?,
        preamp_db: Some(f64_at(peq, 8)),
        bands,
        sources: strict_json(parts[2].0)?,
        licenses: strict_json(parts[3].0)?,
        monitor,
    };
    metadata(&document)?;
    let prepared = Arc::new(prepare(&document, sha256(bytes))?);
    Ok(Profile {
        document,
        prepared,
        bytes: Arc::from(bytes),
    })
}

pub fn read(path: &std::path::Path) -> Result<Profile> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    if f.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES as u64 {
        return Err("invalid_bounds: file size".into());
    }
    let mut bytes = Vec::new();
    f.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    decode(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub fn fixture() -> Document {
        Document {
            monitor: None,
            profile_id: "12272f9e-a3f2-4f64-905b-24d9062b9f6f".into(),
            meta: json!({"schema":"sdaheadphone.meta/1","name":"Test headphones","manufacturer":"","model":"","author":"Test","creationKind":"manual","scope":"model","rendererSampleRate":48000,"stereoMode":"shared-coefficients","conditions":{"anc":"unspecified","vendorEq":"off","padsOrTips":"stock","connection":"unspecified","firmware":"unspecified"},"description":""}),
            preamp_db: Some(0.0),
            bands: vec![],
            sources: json!({"schema":"sdaheadphone.sources/1","entries":[{"id":"author","kind":"manual","title":"Original configuration"}]}),
            licenses: json!({"schema":"sdaheadphone.licenses/1","entries":[{"sourceIds":["author"],"license":"CC0-1.0","attribution":"Test","text":"Original test data, CC0-1.0."}]}),
        }
    }
    #[test]
    fn monitor_extension_is_required_validated_and_preserves_legacy_files() {
        let mut d = fixture();
        let legacy = encode(&d).unwrap();
        assert_eq!(u16_at(&legacy, 10), 0);
        let mut m = MonitorSettings::default();
        m.enabled = true;
        m.level_db = -6.0;
        m.dim = true;
        m.bass_enabled = true;
        m.hardware.enabled = true;
        m.hardware.input_db = 3.0;
        m.outputs.insert(
            "FrontLeft".into(),
            monitor::Output {
                trim_db: -2.0,
                delay_ms: 1.5,
                invert: true,
                muted: false,
            },
        );
        d.monitor = Some(m.clone());
        let bytes = encode(&d).unwrap();
        assert_eq!(u16_at(&bytes, 10), 1);
        let parsed = decode(&bytes).unwrap();
        assert_eq!(parsed.prepared.monitor, Some(m.clone()));
        assert_eq!(encode(&parsed.document).unwrap(), bytes);
        let mut unsupported = bytes.clone();
        unsupported[224..228].copy_from_slice(b"MONX");
        let hash = digest(&unsupported);
        unsupported[56..88].copy_from_slice(&hash);
        assert!(decode(&unsupported).is_err());
        m.hardware.current_a = f32::INFINITY;
        d.monitor = Some(m);
        assert!(encode(&d).is_err());
        assert_eq!(decode(&legacy).unwrap().prepared.monitor, None);
    }
    #[test]
    fn deterministic_round_trip_and_identity_vector() {
        let bytes = encode(&fixture()).unwrap();
        let p = decode(&bytes).unwrap();
        assert_eq!(p.prepared.gain, 1.0);
        assert_eq!(encode(&p.document).unwrap(), bytes);
        let at = u64_at(&bytes, 136) as usize;
        assert_eq!(
            &bytes[at..at + 16],
            &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }
    #[test]
    fn every_truncation_and_single_byte_corruption_is_rejected() {
        let bytes = encode(&fixture()).unwrap();
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n]).is_err(), "truncation {n}");
        }
        for n in 0..bytes.len() {
            let mut bad = bytes.clone();
            bad[n] ^= 1;
            assert!(decode(&bad).is_err(), "corruption {n}");
        }
    }
    #[test]
    fn recomputed_hash_cannot_hide_invalid_layout_or_dsp() {
        let bytes = encode(&fixture()).unwrap();
        for at in [24, 32, 96 + 8, 96 + 16, 96 + 24, 128 + 24] {
            let mut bad = bytes.clone();
            bad[at..at + 4].fill(255);
            let h = digest(&bad);
            bad[56..88].copy_from_slice(&h);
            assert!(decode(&bad).is_err(), "offset {at}");
        }
    }
    #[test]
    fn duplicate_keys_and_oversized_metadata_are_rejected() {
        assert!(strict_json(br#"{"a":1,"a":2}"#).is_err());
        assert!(strict_json(br#"{"a":{"b":1,"b":2}}"#).is_err());
        let mut d = fixture();
        d.meta["name"] = Value::String("x".repeat(129));
        assert!(encode(&d).is_err());
        d = fixture();
        d.licenses["entries"][0]["sourceIds"] = json!(["missing"]);
        assert!(encode(&d).is_err());
    }
    #[test]
    fn equalizer_text_import_preserves_parameters_and_refuses_ambiguous_filters() {
        let text=b"Preamp: -6.5 dB\nFilter 1: ON PK Fc 1000 Hz Gain 6 dB Q 1\nFilter 2: OFF HS Fc 9000 Hz Gain 3 dB Q 0.7";
        let d = import_equalizer(text, "User supplied EQ").unwrap();
        assert_eq!(d.bands.len(), 1);
        assert_eq!(d.bands[0].gain_db, 6.0);
        assert_eq!(d.preamp_db, Some(-6.5));
        assert_eq!(d.sources["entries"][0]["sha256"], sha256(text));
        assert!(import_equalizer(b"Filter 1: ON LS Fc 100 Hz Gain -2 dB", "Missing Q").is_err());
        assert!(import_equalizer(
            b"Channel: L\nFilter 1: ON PK Fc 1000 Hz Gain -1 dB Q 1",
            "One ear"
        )
        .is_err());
        let mut d = fixture();
        d.profile_id = "12272f9e-a3f2-4f64-905b-24d9062b9fé".into();
        assert!(encode(&d).is_err());
    }
    #[test]
    fn headroom_is_fixed_from_filters_and_unstable_inputs_rejected() {
        let mut d = fixture();
        d.bands.push(Band {
            kind: Kind::Peaking,
            frequency_hz: 1000.0,
            q: 1.0,
            gain_db: 6.0,
        });
        assert!(encode(&d).unwrap_err().contains("headroom_exceeded"));
        d.preamp_db = None;
        let p = decode(&encode(&d).unwrap()).unwrap();
        assert!((p.prepared.preamp_db + 6.5).abs() < 1e-6);
        assert!(p.prepared.maximum_response_db <= -0.499);
        for q in [0.0, f64::NAN, 11.0] {
            d.bands[0].q = q;
            assert!(encode(&d).is_err());
        }
    }
}
