//! Imported headphone profiles and device bindings have a lifetime independent
//! of songs. All file/curve work runs on native control threads, not playback.
use sda_headphone::{Prepared, Profile};
use sda_native_renderer::{
    output_device::Bank,
    render_command::{RenderCommand, RenderCommandQueue},
    RuntimeTelemetry,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::{c_char, CStr, CString},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
};
mod debug;

pub type Result<T> = std::result::Result<T, String>;
static NEXT: AtomicU64 = AtomicU64::new(1);
static SERVICES: OnceLock<Mutex<BTreeMap<u64, Arc<Service>>>> = OnceLock::new();
fn services() -> &'static Mutex<BTreeMap<u64, Arc<Service>>> {
    SERVICES.get_or_init(Default::default)
}
pub fn get(id: u64) -> Result<Arc<Service>> {
    services()
        .lock()
        .map_err(|_| "service lock")?
        .get(&id)
        .cloned()
        .ok_or("headphone service unavailable".into())
}
fn revision() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Route {
    #[serde(default)]
    pub platform: String,
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub transport: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub single_output: bool,
}
impl Route {
    fn key(&self) -> Option<String> {
        (self.single_output
            && !self.uid.is_empty()
            && self.uid.len() <= 512
            && !self.transport.is_empty())
        .then(|| serde_json::to_string(&(&self.platform, &self.uid, &self.transport)).unwrap())
    }
}
#[derive(Clone)]
struct Sink {
    generation: u64,
    commands: Arc<RenderCommandQueue>,
    telemetry: Arc<RuntimeTelemetry>,
}
#[derive(Default)]
struct State {
    profiles: BTreeMap<String, Arc<Profile>>,
    bindings: BTreeMap<String, String>,
    route: Route,
    route_revision: u64,
    intent_revision: u64,
    loading: bool,
    load_errors: usize,
    sink: Option<Sink>,
    last_sent: Option<String>,
    requested_revision: u64,
    preview: Option<Arc<Profile>>,
    bound: Option<Arc<Profile>>,
    last_error: String,
    builtin: String,
    deleted: std::collections::HashSet<String>,
    debug: debug::Session,
}
pub struct Service {
    root: PathBuf,
    state: Mutex<State>,
    server: Mutex<Option<debug::Server>>,
    weak: OnceLock<std::sync::Weak<Service>>,
    ready: std::sync::Condvar,
}
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let parent = path.parent().ok_or("invalid storage path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let pending = parent.join(format!(".pending-{}", sda_headphone::new_id()?));
    let result = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&pending)
            .map_err(|e| e.to_string())?;
        f.write_all(bytes)
            .and_then(|_| f.sync_all())
            .map_err(|e| e.to_string())?;
        std::fs::rename(&pending, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(pending);
    }
    result
}
fn read_bindings(root: &Path) -> BTreeMap<String, String> {
    use std::io::Read;
    let Some(mut bytes) = std::fs::File::open(root.join("bindings.json"))
        .ok()
        .and_then(|f| {
            let mut b = Vec::new();
            f.take(131073).read_to_end(&mut b).ok()?;
            (b.len() <= 131072).then_some(b)
        })
    else {
        return BTreeMap::new();
    };
    let mut bindings =
        serde_json::from_slice::<BTreeMap<String, String>>(&bytes).unwrap_or_default();
    bytes.fill(0);
    bindings.retain(|k, v| {
        k.len() <= 1024 && v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit())
    });
    while bindings.len() > 128 {
        bindings.pop_last();
    }
    bindings
}
impl Service {
    pub fn open(root: PathBuf) -> Result<Arc<Self>> {
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let builtin = Arc::new(sda_headphone::decode(include_bytes!(
            "../../../apps/native-renderer/assets/sony-wh1000xm5/profile.sdaheadphone"
        ))?);
        let mut profiles = BTreeMap::new();
        let builtin_hash = builtin.prepared.file_sha256.clone();
        profiles.insert(builtin_hash.clone(), builtin);
        let bindings = read_bindings(&root);
        let service = Arc::new(Self {
            root,
            state: Mutex::new(State {
                loading: true,
                profiles,
                builtin: builtin_hash,
                bindings,
                ..Default::default()
            }),
            server: Mutex::new(None),
            weak: OnceLock::new(),
            ready: std::sync::Condvar::new(),
        });
        let _ = service.weak.set(Arc::downgrade(&service));
        let loader = service.clone();
        std::thread::Builder::new()
            .name("sda-headphone-library".into())
            .spawn(move || loader.load())
            .map_err(|e| e.to_string())?;
        Ok(service)
    }
    fn load(&self) {
        let mut profiles = BTreeMap::new();
        let mut errors = 0;
        if let Ok(dirs) = std::fs::read_dir(self.root.join("profiles")) {
            'dirs: for dir in dirs.flatten().take(65) {
                if dir
                    .file_type()
                    .map_or(true, |t| !t.is_dir() || t.is_symlink())
                {
                    continue;
                }
                if let Ok(files) = std::fs::read_dir(dir.path()) {
                    for file in files.flatten().take(65) {
                        if profiles.len() >= 64 {
                            errors += 1;
                            break 'dirs;
                        }
                        if file
                            .file_type()
                            .map_or(true, |t| !t.is_file() || t.is_symlink())
                            || file.path().extension().is_none_or(|s| s != "sdaheadphone")
                        {
                            continue;
                        }
                        match sda_headphone::read(&file.path()) {
                            Ok(p) => {
                                if dir.file_name().to_str() != Some(p.document.profile_id.as_str())
                                    || file.file_name().to_str()
                                        != Some(
                                            format!("{}.sdaheadphone", p.prepared.file_sha256)
                                                .as_str(),
                                        )
                                {
                                    errors += 1;
                                } else {
                                    profiles.insert(p.prepared.file_sha256.clone(), Arc::new(p));
                                }
                            }
                            Err(_) => errors += 1,
                        }
                    }
                }
            }
        }
        let mut s = lock(&self.state);
        for (k, v) in profiles {
            if s.profiles.len() < 64 && !s.deleted.contains(&k) {
                s.profiles.entry(k).or_insert(v);
            }
        }
        Self::refresh_bound(&mut s);
        s.loading = false;
        s.load_errors = errors;
        self.ready.notify_all();
        // Never change a song that started while the library was still loading.
        // The next native route action, explicit binding or playback uses it.
    }
    fn refresh_bound(s: &mut State) {
        s.bound = s
            .route
            .key()
            .and_then(|k| s.bindings.get(&k))
            .and_then(|hash| s.profiles.get(hash))
            .cloned();
    }
    fn selected(s: &State) -> Option<Arc<Profile>> {
        s.preview.clone().or_else(|| s.bound.clone())
    }
    fn apply(s: &mut State) -> Result<()> {
        let profile = Self::selected(s);
        let hash = profile
            .as_ref()
            .map_or("reference", |p| p.prepared.file_sha256.as_str())
            .to_owned();
        if s.last_sent.as_ref() == Some(&hash) {
            return Ok(());
        }
        let Some(sink) = &s.sink else {
            return Ok(());
        };
        if profile.is_some() && sink.telemetry.headphone_fir_active.load(Ordering::Acquire) {
            return Err("headphone_fir_conflict: disable headphone simulation first".into());
        }
        let sequence = revision();
        let bank = profile.as_ref().map_or_else(
            || Bank::identity(sequence),
            |p| Bank::prepared(&p.prepared, sequence),
        );
        sink.commands
            .push(RenderCommand::OutputProfile {
                bank: Box::new(bank),
            })
            .map_err(|_| "output profile queue full")?;
        s.requested_revision = sequence;
        s.last_sent = Some(hash);
        s.last_error.clear();
        Ok(())
    }
    pub fn cold_selection(&self) -> (Option<Arc<Prepared>>, u64, u64) {
        let mut s = lock(&self.state);
        let profile = Self::selected(&s);
        let rev = revision();
        s.requested_revision = rev;
        (profile.map(|p| p.prepared.clone()), rev, s.intent_revision)
    }
    pub fn attach(
        &self,
        commands: Arc<RenderCommandQueue>,
        telemetry: Arc<RuntimeTelemetry>,
        cold_hash: String,
        cold_intent: u64,
    ) -> u64 {
        let mut s = lock(&self.state);
        let generation = revision();
        s.last_sent = Some(cold_hash);
        s.sink = Some(Sink {
            generation,
            commands,
            telemetry,
        });
        // A background library completion is not a new playback intent.
        // Preserve the cold selection; explicit route/binding actions still win.
        if s.intent_revision != cold_intent {
            if let Err(e) = Self::apply(&mut s) {
                s.last_error = e;
            }
        }
        generation
    }
    pub fn detach(&self, generation: u64) {
        let mut s = lock(&self.state);
        if s.sink
            .as_ref()
            .is_some_and(|sink| sink.generation == generation)
        {
            s.sink = None;
            s.last_sent = None;
        }
    }
    pub fn route(&self, route: Route) -> Result<Value> {
        if route.uid.len() > 512
            || route.name.len() > 512
            || route.transport.len() > 128
            || route.platform.len() > 32
        {
            return Err("invalid route identity".into());
        }
        let mut s = lock(&self.state);
        let changed = s.route.key() != route.key();
        if changed {
            s.route_revision = revision();
            s.intent_revision = revision();
            s.preview = None;
            s.last_sent = None;
            s.debug.disconnect("route_changed");
        }
        s.route = route;
        Self::refresh_bound(&mut s);
        if changed {
            if let Err(e) = Self::apply(&mut s) {
                s.last_error = e;
            }
        }
        drop(s);
        Ok(self.snapshot())
    }
    fn store_bindings(&self, bindings: &BTreeMap<String, String>) -> Result<()> {
        let bytes = serde_json::to_vec(bindings).map_err(|e| e.to_string())?;
        if bindings.len() > 128 || bytes.len() > 131072 {
            return Err("device binding capacity exceeded".into());
        }
        atomic_write(&self.root.join("bindings.json"), &bytes)
    }
    pub fn bind(&self, uid: &str, hash: &str) -> Result<Value> {
        self.bind_context(uid, hash, None)
    }
    fn bind_context(
        &self,
        uid: &str,
        hash: &str,
        expected: Option<(u64, u64, u64)>,
    ) -> Result<Value> {
        let mut s = lock(&self.state);
        if uid != s.route.uid
            || expected.is_some_and(|(r, e, q)| {
                r != s.route_revision || e != s.debug.epoch || q != s.debug.last_sequence
            })
        {
            return Err("route_changed".into());
        }
        let key = s.route.key().ok_or("output has no bindable device ID")?;
        if hash != "reference" && !s.profiles.contains_key(hash) {
            return Err("profile not ready or not imported".into());
        }
        let mut bindings = s.bindings.clone();
        if hash == "reference" {
            bindings.remove(&key);
        } else {
            bindings.insert(key, hash.to_owned());
        }
        self.store_bindings(&bindings)?;
        s.bindings = bindings;
        s.intent_revision = revision();
        if expected.is_none() {
            s.debug.disconnect("binding_changed");
        }
        s.preview = None;
        Self::refresh_bound(&mut s);
        if let Err(e) = Self::apply(&mut s) {
            s.last_error = e;
        }
        drop(s);
        Ok(self.snapshot())
    }
    pub fn import_bytes(&self, bytes: &[u8]) -> Result<Value> {
        self.import_profile(Arc::new(sda_headphone::decode(bytes)?))
    }
    fn import_profile(&self, profile: Arc<Profile>) -> Result<Value> {
        let hash = profile.prepared.file_sha256.clone();
        let bytes = &profile.bytes;
        let mut s = self
            .ready
            .wait_timeout_while(lock(&self.state), std::time::Duration::from_secs(5), |s| {
                s.loading
            })
            .map_err(|_| "profile library lock")?
            .0;
        if s.loading {
            return Err("profile library still preparing; retry import".into());
        }
        if s.profiles.contains_key(&hash) {
            return Ok(profile.summary());
        }
        if s.profiles.len() >= 64 {
            return Err("profile library is full (64)".into());
        }
        let path = self
            .root
            .join("profiles")
            .join(&profile.document.profile_id)
            .join(format!("{hash}.sdaheadphone"));
        atomic_write(&path, bytes)?;
        s.profiles.insert(hash, profile.clone());
        Self::refresh_bound(&mut s);
        Ok(profile.summary())
    }
    pub fn import_file(&self, path: &Path) -> Result<Value> {
        self.import_profile(Arc::new(sda_headphone::read(path)?))
    }
    pub fn profile(&self, hash: &str) -> Result<Arc<Profile>> {
        lock(&self.state)
            .profiles
            .get(hash)
            .cloned()
            .ok_or("profile not imported".into())
    }
    pub fn delete(&self, hash: &str) -> Result<Value> {
        let mut s = lock(&self.state);
        let p = s
            .profiles
            .get(hash)
            .cloned()
            .ok_or("profile not imported")?;
        if s.builtin == hash {
            return Err(
                "built-in profiles cannot be deleted; select original output to disable".into(),
            );
        }
        let mut bindings = s.bindings.clone();
        bindings.retain(|_, v| v != hash);
        self.store_bindings(&bindings)?;
        s.bindings = bindings;
        s.intent_revision = revision();
        s.debug.disconnect("configuration_deleted");
        s.preview = None;
        Self::refresh_bound(&mut s);
        if s.preview
            .as_ref()
            .is_some_and(|p| p.prepared.file_sha256 == hash)
        {
            s.preview = None;
        }
        if let Err(e) = Self::apply(&mut s) {
            s.last_error = e;
            return Err(s.last_error.clone());
        }
        std::fs::remove_file(
            self.root
                .join("profiles")
                .join(&p.document.profile_id)
                .join(format!("{hash}.sdaheadphone")),
        )
        .map_err(|e| e.to_string())?;
        s.profiles.remove(hash);
        s.deleted.insert(hash.to_owned());
        drop(s);
        Ok(self.snapshot())
    }
    pub fn snapshot(&self) -> Value {
        let s = lock(&self.state);
        let selected = Self::selected(&s);
        let baseline = s
            .route
            .key()
            .and_then(|k| s.bindings.get(&k))
            .cloned()
            .unwrap_or_else(|| "reference".into());
        let (actual, target, rejected, bypassed) =
            s.sink.as_ref().map_or((0, 0, 0, false), |sink| {
                let t = &sink.telemetry;
                (
                    t.output_device_current_revision.load(Ordering::Acquire),
                    t.output_device_target_revision.load(Ordering::Acquire),
                    t.output_device_rejected_revision.load(Ordering::Acquire),
                    t.output_device_bypassed.load(Ordering::Acquire),
                )
            });
        json!({"route":s.route,"routeRevision":s.route_revision,"loading":s.loading,"loadErrors":s.load_errors,
            "nativeMonitorEnabled":s.sink.as_ref().is_some_and(|x|x.telemetry.profile_monitor_enabled.load(Ordering::Acquire)),
            "nativeHardwareEnabled":s.sink.as_ref().is_some_and(|x|x.telemetry.profile_hardware_enabled.load(Ordering::Acquire)),
            "profiles":s.profiles.values().map(|p|json!({"id":p.prepared.file_sha256,"profileId":p.document.profile_id,"name":p.document.meta["name"],"model":p.document.meta["model"],"builtin":p.prepared.file_sha256==s.builtin})).collect::<Vec<_>>(),
            "pendingUntilNextPlayback":s.sink.is_some() && s.last_sent.as_deref()!=Some(selected.as_ref().map_or("reference",|p|p.prepared.file_sha256.as_str())),
            "selected":selected.as_ref().map(|p|p.summary()),"baseline":baseline,"preview":s.preview.is_some(),"nativeBackend":s.sink.is_some(),
            "acceptedRevision":s.requested_revision,"activeRevision":actual,"targetRevision":target,
            "rejectedRevision":rejected,"bypassed":bypassed,"error":s.last_error,"parametersReadOnly":true})
    }
    pub fn operation(&self, op: &str, args: Value) -> Result<Value> {
        match op {
            "debugStart" => debug::start(self),
            "debugStop" => {
                debug::stop(self);
                Ok(debug::status(self))
            }
            "debugStatus" => Ok(debug::status(self)),
            "debugApprove" => debug::approve(
                self,
                args["ticket"].as_str().ok_or("missing pairing ticket")?,
                args["allowed"].as_bool().unwrap_or(false),
            ),
            "migrate" => {
                let platform = args["platform"].as_str().ok_or("missing platform")?;
                let transport = args["transport"].as_str().ok_or("missing transport")?;
                let uids = args["uids"]
                    .as_array()
                    .filter(|a| a.len() <= 128)
                    .ok_or("invalid legacy bindings")?;
                let mut s = lock(&self.state);
                let mut bindings = s.bindings.clone();
                for uid in uids {
                    let route = Route {
                        platform: platform.into(),
                        transport: transport.into(),
                        uid: uid
                            .as_str()
                            .filter(|s| s.len() <= 512)
                            .ok_or("invalid UID")?
                            .into(),
                        single_output: true,
                        ..Default::default()
                    };
                    if let Some(key) = route.key() {
                        bindings.entry(key).or_insert(s.builtin.clone());
                    }
                }
                self.store_bindings(&bindings)?;
                s.bindings = bindings;
                Self::refresh_bound(&mut s);
                Ok(json!({"migrated":true}))
            }
            "selection" => {
                let s = lock(&self.state);
                let p = Self::selected(&s);
                Ok(
                    json!({"requiresNativeRenderer":p.is_some(),"id":p.map(|p|p.prepared.file_sha256.clone())}),
                )
            }
            "snapshot" => Ok(self.snapshot()),
            "route" => self.route(serde_json::from_value(args).map_err(|e| e.to_string())?),
            "bind" => self.bind(
                args["uid"].as_str().ok_or("missing UID")?,
                args["id"].as_str().ok_or("missing profile ID")?,
            ),
            "import" => self.import_file(Path::new(
                args["path"].as_str().ok_or("missing profile path")?,
            )),
            "detail" => Ok(self
                .profile(args["id"].as_str().ok_or("missing profile ID")?)?
                .summary()),
            "delete" => self.delete(args["id"].as_str().ok_or("missing profile ID")?),
            "export" => {
                let p = self.profile(args["id"].as_str().ok_or("missing profile ID")?)?;
                let dest = PathBuf::from(args["path"].as_str().ok_or("missing export path")?);
                atomic_write(&dest, &p.bytes)?;
                Ok(json!({"path":dest,"fileSha256":p.prepared.file_sha256}))
            }
            _ => Err("unsupported or read-only headphone operation".into()),
        }
    }
}

fn json_reply(value: Result<Value>) -> *mut c_char {
    let value = match value {
        Ok(value) => json!({"ok":true,"value":value}),
        Err(e) => json!({"ok":false,"error":e}),
    };
    CString::new(value.to_string()).unwrap().into_raw()
}
unsafe fn arg<'a>(p: *const c_char) -> Result<&'a str> {
    if p.is_null() {
        return Err("null argument".into());
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|e| e.to_string())
}
#[no_mangle]
pub unsafe extern "C" fn sda_headphone_create(root: *const c_char) -> u64 {
    std::panic::catch_unwind(|| {
        let root = unsafe { arg(root) }.ok()?;
        let service = Service::open(root.into()).ok()?;
        let id = revision();
        lock(services()).insert(id, service);
        Some(id)
    })
    .ok()
    .flatten()
    .unwrap_or(0)
}
#[no_mangle]
pub extern "C" fn sda_headphone_destroy(id: u64) {
    if let Some(service) = lock(services()).remove(&id) {
        debug::stop(&service);
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_headphone_command(
    id: u64,
    op: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    json_reply(
        std::panic::catch_unwind(|| {
            let service = get(id)?;
            service.operation(
                unsafe { arg(op) }?,
                sda_headphone::strict_json(unsafe { arg(args) }?.as_bytes())?,
            )
        })
        .unwrap_or_else(|_| Err("native headphone control panic".into())),
    )
}
#[no_mangle]
pub unsafe extern "C" fn sda_headphone_string_free(p: *mut c_char) {
    if !p.is_null() {
        drop(unsafe { CString::from_raw(p) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn service() -> Arc<Service> {
        let root = std::env::temp_dir().join(format!(
            "sda-headphone-tests-{}",
            sda_headphone::new_id().unwrap()
        ));
        Service::open(root).unwrap()
    }
    pub(super) fn ready(service: &Service) {
        let start = std::time::Instant::now();
        while service.snapshot()["loading"] == true {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    pub(super) fn route(uid: &str) -> Route {
        Route {
            platform: "ios".into(),
            uid: uid.into(),
            transport: "BluetoothA2DPOutput".into(),
            name: "Renamable device".into(),
            single_output: true,
        }
    }
    #[test]
    fn library_completion_between_cold_selection_and_attach_does_not_change_playback() {
        let service = service();
        ready(&service);
        service.route(route("startup-output")).unwrap();
        let (profile, _, intent) = service.cold_selection();
        assert!(profile.is_none());
        // Model the loader completing after the engine consumed its cold plan.
        {
            let mut s = lock(&service.state);
            let hash = s.builtin.clone();
            let key = s.route.key().unwrap();
            s.bindings.insert(key, hash);
            Service::refresh_bound(&mut s);
        }
        let commands = Arc::new(RenderCommandQueue::new(16));
        service.attach(
            commands.clone(),
            Arc::new(RuntimeTelemetry::default()),
            "reference".into(),
            intent,
        );
        assert_eq!(commands.pending_len_for_debug(), 0);
        assert_eq!(service.snapshot()["pendingUntilNextPlayback"], true);
        // An explicit binding after the cold plan must still reach the worker.
        let builtin = lock(&service.state).builtin.clone();
        service.bind("startup-output", &builtin).unwrap();
        assert_eq!(commands.pending_len_for_debug(), 1);
    }
    #[test]
    fn import_is_independent_of_device_identity_and_binding_is_local() {
        let service = service();
        ready(&service);
        service.route(route("private-device-one")).unwrap();
        let builtin = sda_headphone::decode(include_bytes!(
            "../../../apps/native-renderer/assets/sony-wh1000xm5/profile.sdaheadphone"
        ))
        .unwrap();
        let mut document = builtin.document;
        document.profile_id = sda_headphone::new_id().unwrap();
        let bytes = sda_headphone::encode(&document).unwrap();
        let result = service.import_bytes(&bytes).unwrap();
        let hash = result["id"].as_str().unwrap();
        assert!(service.snapshot()["selected"].is_null());
        assert!(!bytes.windows(18).any(|s| s == b"private-device-one"));
        service.bind("private-device-one", hash).unwrap();
        assert_eq!(service.snapshot()["selected"]["id"], hash);
        let mut renamed = route("private-device-one");
        renamed.name = "Changed display name".into();
        service.route(renamed).unwrap();
        assert_eq!(service.snapshot()["baseline"], hash);
        service.route(route("private-device-two")).unwrap();
        assert!(service.snapshot()["selected"].is_null());
        assert!(service
            .bind("private-device-one", hash)
            .unwrap_err()
            .contains("route_changed"));
        let restored = Service::open(service.root.clone()).unwrap();
        ready(&restored);
        restored.route(route("private-device-one")).unwrap();
        assert_eq!(restored.snapshot()["baseline"], hash);
        service.delete(hash).unwrap();
        assert!(service.profile(hash).is_err());
    }
    #[test]
    fn failed_import_duplicate_import_and_read_only_contract_preserve_binding() {
        let service = service();
        ready(&service);
        service.route(route("my-output")).unwrap();
        let bytes = include_bytes!(
            "../../../apps/native-renderer/assets/sony-wh1000xm5/profile.sdaheadphone"
        );
        let hash = sda_headphone::sha256(bytes);
        service.bind("my-output", &hash).unwrap();
        let count = service.snapshot()["profiles"].as_array().unwrap().len();
        service.import_bytes(bytes).unwrap();
        assert_eq!(
            service.snapshot()["profiles"].as_array().unwrap().len(),
            count
        );
        let mut corrupt = bytes.to_vec();
        corrupt[200] ^= 1;
        assert!(service.import_bytes(&corrupt).is_err());
        assert_eq!(service.snapshot()["baseline"], hash);
        assert!(service.operation("edit", json!({"gainDb":12})).is_err());
        assert!(service.operation("build", json!({})).is_err());
        assert_eq!(service.snapshot()["parametersReadOnly"], true);
    }
}
