//! Opt-in, paired TLS control server. Owns only configuration transactions;
//! PCM, decoding and render timing never travel over this connection.
use super::*;
use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize},
        Weak,
    },
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

fn secret() -> Result<String> {
    Ok(format!(
        "{}{}",
        sda_headphone::new_id()?.replace('-', ""),
        sda_headphone::new_id()?.replace('-', "")
    ))
}
fn code() -> Result<String> {
    let s = secret()?;
    let hash = sda_headphone::sha256(s.as_bytes());
    Ok(format!(
        "{:08}",
        u32::from_str_radix(&hash[..8], 16).unwrap() % 100000000
    ))
}
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
struct Peer {
    ticket: String,
    name: String,
    created: Instant,
    approved: bool,
    token: String,
}
pub(super) struct Session {
    enabled: bool,
    pub(super) epoch: u64,
    port: u16,
    fingerprint: String,
    code: String,
    code_time: Instant,
    attempts: u32,
    peer: Option<Peer>,
    last_seen: Instant,
    last_control: Instant,
    pub(super) last_sequence: u64,
    last_snapshot: Option<Instant>,
    accepted: u64,
    prepared: u64,
    applied: VecDeque<(u64, u64)>,
    draft: Option<Arc<Profile>>,
    detail: String,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            enabled: false,
            epoch: 0,
            port: 0,
            fingerprint: String::new(),
            code: String::new(),
            code_time: Instant::now(),
            attempts: 0,
            peer: None,
            last_seen: Instant::now(),
            last_control: Instant::now(),
            last_sequence: 0,
            last_snapshot: None,
            accepted: 0,
            prepared: 0,
            applied: VecDeque::new(),
            draft: None,
            detail: String::new(),
        }
    }
}
impl Session {
    pub(super) fn disconnect(&mut self, reason: &str) {
        self.peer = None;
        self.draft = None;
        self.applied.clear();
        self.last_sequence = 0;
        self.last_snapshot = None;
        self.accepted = 0;
        self.prepared = 0;
        self.epoch = revision();
        self.detail = reason.into();
        if self.enabled && self.attempts < 5 {
            self.code = code().unwrap_or_default();
            self.code_time = Instant::now();
        }
    }
    fn sequence_for(&self, revision: u64) -> u64 {
        self.applied
            .iter()
            .rev()
            .find(|(r, _)| *r == revision)
            .map_or(0, |(_, s)| *s)
    }
}
pub(super) struct Server {
    stop: Arc<AtomicBool>,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

pub(super) fn status(service: &Service) -> Value {
    let s = lock(&service.state);
    let d = &s.debug;
    json!({"enabled":d.enabled,"port":d.port,"fingerprint":d.fingerprint,"code":d.code,
        "sessionEpoch":d.epoch,"connected":d.peer.as_ref().is_some_and(|p|p.approved),
        "pending":d.peer.as_ref().filter(|p|!p.approved).map(|p|json!({"ticket":p.ticket,"name":p.name})),"detail":d.detail})
}
pub(super) fn approve(service: &Service, ticket: &str, allowed: bool) -> Result<Value> {
    let mut s = lock(&service.state);
    let d = &mut s.debug;
    let peer = d
        .peer
        .as_mut()
        .filter(|p| equal(&p.ticket, ticket) && p.created.elapsed() < Duration::from_secs(120))
        .ok_or("pairing_expired")?;
    if allowed {
        peer.approved = true;
        d.last_seen = Instant::now();
        d.last_control = Instant::now();
        d.detail = "connected".into();
    } else {
        d.disconnect("pairing_denied");
        d.code = code()?;
        d.code_time = Instant::now();
    }
    drop(s);
    Ok(status(service))
}
fn listener(port: u16) -> Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let dual = (|| -> std::io::Result<TcpListener> {
        let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_only_v6(false)?;
        socket.bind(&std::net::SocketAddr::from(([0_u16; 8], port)).into())?;
        socket.listen(8)?;
        socket.set_nonblocking(true)?;
        Ok(socket.into())
    })();
    dual.or_else(|_| {
        let listener = TcpListener::bind(std::net::SocketAddr::from(([0, 0, 0, 0], port)))?;
        listener.set_nonblocking(true)?;
        Ok(listener)
    })
    .map_err(|e: std::io::Error| e.to_string())
}
pub(super) fn start(service: &Service) -> Result<Value> {
    start_at(service, false)
}
fn start_at(service: &Service, loopback: bool) -> Result<Value> {
    let mut slot = lock(&service.server);
    if slot.is_some() {
        drop(slot);
        return Ok(status(service));
    }
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["sda-headphone.local".into()])
            .map_err(|e| e.to_string())?;
    let fingerprint = sda_headphone::sha256(cert.der().as_ref());
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(signing_key.serialize_der());
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| e.to_string())?
    .with_no_client_auth()
    .with_single_cert(vec![cert.der().clone()], key.into())
    .map_err(|e| e.to_string())?;
    let listener = if loopback {
        let l = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).map_err(|e| e.to_string())?;
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        l
    } else {
        listener(45873).or_else(|_| listener(0))?
    };
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let weak = service
        .weak
        .get()
        .ok_or("service lifetime unavailable")?
        .clone();
    {
        let mut s = lock(&service.state);
        s.debug = Session {
            enabled: true,
            epoch: revision(),
            port,
            fingerprint,
            code: code()?,
            ..Default::default()
        };
    }
    let config = Arc::new(config);
    let clients = Arc::new(AtomicUsize::new(0));
    let spawned = std::thread::Builder::new()
        .name("sda-headphone-tls".into())
        .spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                let Some(service) = weak.upgrade() else { break };
                tick(&service);
                drop(service);
                match listener.accept() {
                    Ok((stream, _)) => {
                        if clients.fetch_add(1, Ordering::AcqRel) >= 4 {
                            clients.fetch_sub(1, Ordering::AcqRel);
                            drop(stream);
                            continue;
                        }
                        let weak = weak.clone();
                        let config = config.clone();
                        let clients = clients.clone();
                        let fallback = clients.clone();
                        if std::thread::Builder::new()
                            .name("sda-headphone-request".into())
                            .spawn(move || {
                                let result = serve(stream, config, weak);
                                #[cfg(test)]
                                if let Err(error) = result {
                                    eprintln!("Headphone loopback transport: {error}");
                                }
                                #[cfg(not(test))]
                                let _ = result;
                                clients.fetch_sub(1, Ordering::AcqRel);
                            })
                            .is_err()
                        {
                            fallback.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Err(_) => break,
                }
            }
        });
    if let Err(e) = spawned {
        lock(&service.state).debug.enabled = false;
        return Err(e.to_string());
    }
    *slot = Some(Server { stop });
    drop(slot);
    Ok(status(service))
}
pub(super) fn stop(service: &Service) {
    let server = lock(&service.server).take();
    drop(server);
    let mut s = lock(&service.state);
    s.debug.enabled = false;
    s.debug.disconnect("stopped");
    s.preview = None;
    if let Err(e) = Service::apply(&mut s) {
        s.last_error = e;
    }
}
fn tick(service: &Service) {
    let mut s = lock(&service.state);
    let d = &mut s.debug;
    let expired = d.peer.as_ref().is_some_and(|p| {
        if p.approved {
            d.last_seen.elapsed() > Duration::from_secs(5)
                || d.last_control.elapsed() > Duration::from_secs(600)
        } else {
            p.created.elapsed() > Duration::from_secs(120)
        }
    });
    if expired {
        d.disconnect("session_expired");
        d.code = code().unwrap_or_default();
        d.code_time = Instant::now();
        s.preview = None;
        if let Err(e) = Service::apply(&mut s) {
            s.last_error = e;
        }
    } else if d.peer.is_none() && d.attempts < 5 && d.code_time.elapsed() > Duration::from_secs(120)
    {
        d.code = code().unwrap_or_default();
        d.code_time = Instant::now();
    }
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}
fn read_request(stream: &mut impl Read) -> Result<Request> {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= 8192 {
            return Err("header_too_large".into());
        }
        stream.read_exact(&mut byte).map_err(|e| e.to_string())?;
        head.push(byte[0]);
    }
    let head = std::str::from_utf8(&head).map_err(|_| "invalid_http")?;
    let mut lines = head.split("\r\n");
    let first = lines
        .next()
        .ok_or("invalid_http")?
        .split(' ')
        .collect::<Vec<_>>();
    if first.len() != 3 || first[2] != "HTTP/1.1" || !["GET", "POST"].contains(&first[0]) {
        return Err("invalid_http".into());
    }
    let mut headers = HashMap::new();
    for line in lines.filter(|l| !l.is_empty()) {
        let (k, v) = line.split_once(':').ok_or("invalid_http")?;
        let key = k.trim().to_ascii_lowercase();
        if key.is_empty() || headers.insert(key, v.trim().to_owned()).is_some() {
            return Err("duplicate_http_header".into());
        }
    }
    if headers.contains_key("transfer-encoding") {
        return Err("chunked_body_not_supported".into());
    }
    let length = headers.get("content-length").map_or(Ok(0), |s| {
        s.parse::<usize>().map_err(|_| "invalid_content_length")
    })?;
    if length > sda_headphone::MAX_BYTES || (first[0] == "GET" && length != 0) {
        return Err("body_too_large".into());
    }
    let mut body = vec![0_u8; length];
    stream.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Request {
        method: first[0].into(),
        path: first[1].into(),
        headers,
        body,
    })
}
fn serve(stream: TcpStream, config: Arc<rustls::ServerConfig>, weak: Weak<Service>) -> Result<()> {
    // Windows accepted sockets inherit the nonblocking listener setting.
    // Each bounded TLS request has its own control thread and blocking timeout.
    stream.set_nonblocking(false).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let tls = rustls::ServerConnection::new(config).map_err(|e| e.to_string())?;
    let mut stream = rustls::StreamOwned::new(tls, stream);
    let response = read_request(&mut stream).and_then(|request| {
        weak.upgrade()
            .ok_or("session_expired".into())
            .and_then(|s| handle(&s, request))
    });
    let (status, body) = match response {
        Ok((status, value)) => (status, value),
        Err(error) => {
            let status = if error.contains("rate_limit") {
                429
            } else if error.contains("unauthorized") {
                401
            } else if error.contains("session")
                || error.contains("route_changed")
                || error.contains("conflict")
                || error.contains("native_backend")
            {
                409
            } else if error.contains("pairing_denied") {
                403
            } else {
                400
            };
            (status, json!({"error":error}))
        }
    };
    let mut bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let status = if bytes.len() > 16384 {
        bytes = br#"{"error":"snapshot_too_large"}"#.to_vec();
        500
    } else {
        status
    };
    let header=format!("HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",if status<300{"OK"}else{"Error"},bytes.len());
    stream
        .write_all(header.as_bytes())
        .and_then(|_| stream.write_all(&bytes))
        .and_then(|_| stream.flush())
        .map_err(|e| e.to_string())
}
fn json_body(request: &Request) -> Result<Value> {
    if request.body.len() > 16384 {
        return Err("control_body_too_large".into());
    }
    sda_headphone::strict_json(&request.body)
}
fn context(request: &Request) -> Result<Value> {
    let Some((_, query)) = request.path.split_once('?') else {
        return Err("missing_control_context".into());
    };
    let mut values = serde_json::Map::new();
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').ok_or("invalid_control_context")?;
        if values.contains_key(k) {
            return Err("invalid_control_context".into());
        }
        if k == "baseline" {
            if v != "reference" && (v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit())) {
                return Err("invalid_baseline".into());
            }
            values.insert(k.into(), v.into());
        } else {
            values.insert(
                k.into(),
                Value::from(v.parse::<u64>().map_err(|_| "invalid_control_context")?),
            );
        }
    }
    Ok(Value::Object(values))
}
fn authorize(s: &mut State, request: &Request) -> Result<()> {
    if !s.debug.enabled {
        return Err("unauthorized: service stopped".into());
    }
    let token = request
        .headers
        .get("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or("unauthorized")?;
    let peer = s
        .debug
        .peer
        .as_ref()
        .filter(|p| p.approved && equal(&p.token, token))
        .ok_or("unauthorized: session expired")?;
    let _ = peer;
    s.debug.last_seen = Instant::now();
    Ok(())
}
fn begin(s: &mut State, request: &Request, args: &Value) -> Result<u64> {
    authorize(s, request)?;
    let seq = args["commandSequence"].as_u64().ok_or("invalid_sequence")?;
    let baseline = s
        .route
        .key()
        .and_then(|k| s.bindings.get(&k))
        .map_or("reference", String::as_str);
    if args["sessionEpoch"].as_u64() != Some(s.debug.epoch)
        || args["routeRevision"].as_u64() != Some(s.route_revision)
        || args["baseline"].as_str() != Some(baseline)
        || seq <= s.debug.last_sequence
    {
        return Err("session_or_route_changed".into());
    }
    if s.sink.is_none() {
        return Err("native_backend_required".into());
    }
    if s.debug.last_control.elapsed() < Duration::from_millis(240) && s.debug.last_sequence != 0 {
        return Err("preview_rate_limit".into());
    }
    s.debug.last_sequence = seq;
    s.debug.accepted = seq;
    s.debug.last_control = Instant::now();
    Ok(seq)
}
fn record(s: &mut State, seq: u64) {
    s.debug.prepared = seq;
    s.debug.applied.push_back((s.requested_revision, seq));
    while s.debug.applied.len() > 16 {
        s.debug.applied.pop_front();
    }
}
fn remote_snapshot(service: &Service) -> Value {
    let s = lock(&service.state);
    let t = s.sink.as_ref().map(|sink| &sink.telemetry);
    let active = t.map_or(0, |t| {
        t.output_device_current_revision.load(Ordering::Acquire)
    });
    let rejected = t.map_or(false, |t| {
        t.output_device_rejected_revision.load(Ordering::Acquire) == s.requested_revision
    });
    let bypassed = t.is_some_and(|t| t.output_device_bypassed.load(Ordering::Acquire));
    json!({"route":s.route,"routeRevision":s.route_revision,"baseline":s.route.key().and_then(|k|s.bindings.get(&k)).map_or("reference",String::as_str),
        "nativeMonitorEnabled":t.is_some_and(|t|t.profile_monitor_enabled.load(Ordering::Acquire)),"nativeHardwareEnabled":t.is_some_and(|t|t.profile_hardware_enabled.load(Ordering::Acquire)),
        "nativeBackend":s.sink.is_some(),"sessionEpoch":s.debug.epoch,"acceptedSequence":s.debug.accepted,"preparedSequence":s.debug.prepared,
        "activeSequence":if rejected || bypassed{0}else{s.debug.sequence_for(active)},"preview":s.preview.is_some(),"error":if rejected{"native_profile_rejected"}else if bypassed{"current_render_path_bypasses_headphone_profile"}else{s.last_error.as_str()}})
}
fn handle(service: &Service, request: Request) -> Result<(u16, Value)> {
    let path = request.path.split('?').next().unwrap_or("");
    if path == "/v1/pair" && request.method == "POST" {
        let args = json_body(&request)?;
        let mut s = lock(&service.state);
        let d = &mut s.debug;
        if !d.enabled {
            return Err("pairing_denied: service stopped".into());
        }
        if let Some(ticket) = args["ticket"].as_str() {
            let p = d
                .peer
                .as_ref()
                .filter(|p| {
                    equal(&p.ticket, ticket) && p.created.elapsed() < Duration::from_secs(120)
                })
                .ok_or("pairing_denied: request expired")?;
            return Ok(if p.approved {
                (200, json!({"token":p.token,"sessionEpoch":d.epoch}))
            } else {
                (202, json!({"pending":true}))
            });
        }
        if d.attempts >= 5 {
            return Err("pairing_denied: restart service".into());
        }
        if !args["code"].as_str().is_some_and(|v| equal(v, &d.code))
            || d.code_time.elapsed() > Duration::from_secs(120)
        {
            d.attempts += 1;
            if d.attempts >= 5 {
                d.detail = "pairing_locked".into();
            }
            return Err("pairing_denied: wrong or expired code".into());
        }
        if d.peer.is_some() {
            return Err("pairing_denied: another editor is connected".into());
        }
        let ticket = secret()?;
        d.peer = Some(Peer {
            ticket: ticket.clone(),
            token: secret()?,
            name: args["clientName"]
                .as_str()
                .unwrap_or("Desktop")
                .chars()
                .take(128)
                .collect(),
            created: Instant::now(),
            approved: false,
        });
        return Ok((202, json!({"ticket":ticket})));
    }
    {
        let mut s = lock(&service.state);
        authorize(&mut s, &request)?;
    }
    match (request.method.as_str(), path) {
        ("GET", "/v1/capabilities") => Ok((
            200,
            json!({"version":1,"formatMinor":3,"monitorParameters":true,"perEarHptf":true,"perEarHptfFir":true,"maxHptfFirTaps":sda_headphone::MAX_HPTF_FIR_TAPS_PER_EAR,"sampleRate":48000,"maxBytes":sda_headphone::MAX_BYTES,"algorithm":sda_headphone::HPTF_ALGORITHM_FIR,"mobileParametersReadOnly":true}),
        )),
        ("GET", "/v1/snapshot") => {
            let mut s = lock(&service.state);
            if s.debug
                .last_snapshot
                .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
            {
                return Err("snapshot_rate_limit".into());
            }
            s.debug.last_snapshot = Some(Instant::now());
            drop(s);
            Ok((200, remote_snapshot(service)))
        }
        ("POST", "/v1/end") => {
            let args = json_body(&request)?;
            let mut s = lock(&service.state);
            if args["sessionEpoch"].as_u64() != Some(s.debug.epoch) {
                return Err("session_expired".into());
            }
            s.debug.disconnect("disconnected");
            s.debug.code = code()?;
            s.debug.code_time = Instant::now();
            s.preview = None;
            Service::apply(&mut s)?;
            Ok((200, json!({"disconnected":true})))
        }
        ("POST", "/v1/preview") | ("POST", "/v1/commit") => {
            let args = context(&request)?;
            let (seq, route, epoch) = {
                let mut s = lock(&service.state);
                let seq = begin(&mut s, &request, &args)?;
                (seq, s.route.clone(), s.debug.epoch)
            };
            let profile = Arc::new(sda_headphone::decode(&request.body)?);
            if path == "/v1/commit" {
                service.import_profile(profile.clone())?;
                {
                    let s = lock(&service.state);
                    if s.debug.epoch != epoch
                        || s.debug.last_sequence != seq
                        || s.route_revision != args["routeRevision"].as_u64().unwrap()
                    {
                        return Err("session_or_route_changed".into());
                    }
                }
                service.bind_context(
                    &route.uid,
                    &profile.prepared.file_sha256,
                    Some((args["routeRevision"].as_u64().unwrap(), epoch, seq)),
                )?;
                let mut s = lock(&service.state);
                if s.debug.epoch != epoch {
                    return Err("session_expired".into());
                }
                record(&mut s, seq);
                s.debug.draft = None;
            } else {
                let mut s = lock(&service.state);
                if s.debug.epoch != epoch
                    || s.debug.last_sequence != seq
                    || s.route_revision != args["routeRevision"].as_u64().unwrap()
                {
                    return Err("session_or_route_changed".into());
                }
                let previous = s.preview.replace(profile.clone());
                if let Err(error) = Service::apply(&mut s) {
                    s.preview = previous;
                    return Err(error);
                }
                s.debug.draft = Some(profile);
                record(&mut s, seq);
            }
            Ok((202, json!({"acceptedSequence":seq,"preparedSequence":seq})))
        }
        ("POST", "/v1/compare") => {
            let args = json_body(&request)?;
            let mut s = lock(&service.state);
            let seq = begin(&mut s, &request, &args)?;
            let next = match args["selection"].as_str() {
                Some("baseline") => None,
                Some("preview") => Some(s.debug.draft.clone().ok_or("no_preview_ready")?),
                _ => return Err("invalid_comparison".into()),
            };
            let previous = std::mem::replace(&mut s.preview, next);
            if let Err(e) = Service::apply(&mut s) {
                s.preview = previous;
                return Err(e);
            }
            record(&mut s, seq);
            Ok((202, json!({"acceptedSequence":seq})))
        }
        _ => Err("unsupported_debug_operation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn service() -> Arc<Service> {
        super::super::tests::service()
    }
    fn request(method: &str, path: &str, args: Value, token: Option<&str>) -> Request {
        Request {
            method: method.into(),
            path: path.into(),
            headers: token
                .map(|t| HashMap::from([("authorization".into(), format!("Bearer {t}"))]))
                .unwrap_or_default(),
            body: serde_json::to_vec(&args).unwrap(),
        }
    }
    #[test]
    fn pairing_requires_phone_approval_and_wrong_tokens_do_not_apply() {
        let service = service();
        let enabled = start_at(&service, true).unwrap();
        assert!(
            handle(&service, request("GET", "/v1/snapshot", Value::Null, None))
                .unwrap_err()
                .contains("unauthorized")
        );
        let (_, paired) = handle(
            &service,
            request(
                "POST",
                "/v1/pair",
                json!({"code":enabled["code"],"clientName":"Test editor"}),
                None,
            ),
        )
        .unwrap();
        let ticket = paired["ticket"].as_str().unwrap();
        let (_, waiting) = handle(
            &service,
            request("POST", "/v1/pair", json!({"ticket":ticket}), None),
        )
        .unwrap();
        assert!(waiting.get("token").is_none());
        approve(&service, ticket, true).unwrap();
        let (_, ready) = handle(
            &service,
            request("POST", "/v1/pair", json!({"ticket":ticket}), None),
        )
        .unwrap();
        let token = ready["token"].as_str().unwrap();
        assert!(handle(
            &service,
            request("GET", "/v1/snapshot", Value::Null, Some(token))
        )
        .is_ok());
        assert!(handle(
            &service,
            request("GET", "/v1/snapshot", Value::Null, Some("wrong"))
        )
        .is_err());
        {
            let mut s = lock(&service.state);
            s.preview = Some(s.profiles.values().next().unwrap().clone());
            s.debug.last_seen = Instant::now() - Duration::from_secs(6);
        }
        tick(&service);
        assert!(lock(&service.state).preview.is_none());
        assert!(handle(
            &service,
            request("GET", "/v1/snapshot", Value::Null, Some(token))
        )
        .is_err());
        stop(&service);
    }
    #[test]
    fn http_limits_and_duplicate_headers_are_rejected_before_allocation() {
        for bytes in [
            b"POST /v1/preview HTTP/1.1\r\nContent-Length: 999999999\r\n\r\n".as_slice(),
            b"POST / HTTP/1.1\r\nContent-Length: 0\r\ncontent-length: 1\r\n\r\n",
            b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n",
        ] {
            assert!(read_request(&mut std::io::Cursor::new(bytes)).is_err());
        }
    }
    #[test]
    #[ignore = "explicit loopback TLS + Electron native-tool integration probe"]
    fn sda_headphone_debug_loopback_probe() {
        let file = PathBuf::from(
            std::env::var_os("SDA_HEADPHONE_DEBUG_READY").expect("probe receipt path"),
        );
        let service = service();
        super::super::tests::ready(&service);
        service
            .route(super::super::tests::route("loopback-test-output"))
            .unwrap();
        let (profile, rev, intent) = service.cold_selection();
        let mut engine = Box::new(sda_native_renderer::Engine::new(48000, 2));
        engine
            .set_output_profile_bank(
                profile
                    .as_ref()
                    .map_or_else(|| Bank::identity(rev), |p| Bank::prepared(p, rev)),
            )
            .unwrap();
        let commands = Arc::new(RenderCommandQueue::new(128));
        let telemetry = Arc::new(RuntimeTelemetry::default());
        let fifo = Arc::new(sda_native_renderer::stereo_fifo::StereoFifo::new(4096));
        sda_native_renderer::spawn_render_worker(engine, commands.clone(), fifo, telemetry.clone());
        service.attach(
            commands.clone(),
            telemetry.clone(),
            "reference".into(),
            intent,
        );
        let enabled = start_at(&service, true).unwrap();
        std::fs::write(&file,serde_json::to_vec(&json!({"port":enabled["port"],"fingerprint":enabled["fingerprint"],"code":enabled["code"]})).unwrap()).unwrap();
        let start = Instant::now();
        while !file.with_extension("stop").exists() {
            assert!(
                start.elapsed() < Duration::from_secs(55),
                "loopback probe timed out"
            );
            if let Some(ticket) = status(&service)["pending"]["ticket"].as_str() {
                approve(&service, ticket, true).unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lock(&service.state).preview.is_none());
        assert!(lock(&service.state).debug.peer.is_none());
        assert!(
            service.snapshot()["baseline"].as_str().unwrap() != "reference",
            "commit did not install and bind the profile"
        );
        stop(&service);
        telemetry.shutdown_requested.store(true, Ordering::Release);
        let _ = commands.push(RenderCommand::Command(
            sda_native_renderer::Command::Shutdown,
        ));
        println!("Loopback TLS integration completed; committed binding retained, preview and session cleared.");
    }
}
