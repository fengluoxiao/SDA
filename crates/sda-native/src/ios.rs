//! iOS C boundary. Control calls serialized; callback uses only the SPSC FIFO.
//! Host must stop/detach AVAudioSourceNode before closing its opaque handle.
use crate::*;
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};
use std::sync::{atomic::Ordering, OnceLock};
#[derive(Default)]
struct PullOutput {
    state: OnceLock<(Arc<stereo_fifo::StereoFifo>, Arc<RuntimeTelemetry>)>,
}
impl AudioOutput for PullOutput {
    fn run(
        self: Arc<Self>,
        fifo: Arc<stereo_fifo::StereoFifo>,
        telemetry: Arc<RuntimeTelemetry>,
        _: Arc<render_command::RenderCommandQueue>,
    ) {
        let _ = self.state.set((fifo, telemetry.clone()));
        while !telemetry.shutdown_requested.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct IosEngineConfig {
    #[serde(flatten)]
    engine: EngineConfig,
    source_codec: Option<String>,
    output_device_profile: Option<sda_native_renderer::output_device::Profile>,
    headphone_service: Option<u64>,
}

#[derive(Default,serde::Deserialize)]
#[serde(rename_all="camelCase")]
struct OutputRoute {
    #[serde(default)] uid:String,#[serde(default)] bound_uid:String,
    #[serde(default)] profile:sda_native_renderer::output_device::Profile,
    #[serde(default)] bluetooth_a2dp:bool,
}
impl OutputRoute {
    fn profile(&self)->sda_native_renderer::output_device::Profile {
        sda_native_renderer::output_device::profile_for_binding(&self.uid,&self.bound_uid,self.profile,self.bluetooth_a2dp)
    }
}
struct Host {
    // Immutable contract for compressed readers. ALAC, MP3 and MPEG-H
    // initialize through their dedicated source APIs instead.
    compressed_codec: Option<String>,
    last_tracking_pose: Mutex<Option<[f32;4]>>,
    orientation: Mutex<crate::headphone_orientation::HeadOrientation>,
    alac: Mutex<crate::alac_pcm::AlacPcm>,
    engine: Mutex<MobileEngine>,
    output: Arc<PullOutput>,
}

#[cfg(test)]
mod joc_sparse_tests {
    use super::*;

    #[test]
    fn joc_sparse_command_validates_and_reports_native_acceptance() {
        let host = Host {
            compressed_codec: None, last_tracking_pose: Mutex::new(None),
            orientation: Mutex::new(Default::default()), alac: Mutex::new(Default::default()),
            engine: Mutex::new(MobileEngine::new(EngineConfig::default(), None).unwrap()),
            output: Arc::new(PullOutput::default()),
        };
        let pointer = (&host as *const Host).cast_mut().cast();
        let command = CString::new("jocSparsePredictorRestart").unwrap();
        let invoke = |operation: &CStr, args: &str| {
            let args = CString::new(args).unwrap();
            let output = unsafe { sda_ios_command(pointer, operation.as_ptr(), args.as_ptr()) };
            let value: Value = serde_json::from_str(unsafe { CStr::from_ptr(output) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(output); }
            value
        };
        assert_eq!(invoke(&command, "{}") ["ok"], false);
        assert!(!host.engine.lock().unwrap().joc_sparse_predictor_restart());
        for _ in 0..2 { assert_eq!(invoke(&command, r#"{"enabled":true}"#)["ok"], true); }
        let status = invoke(&CString::new("status").unwrap(), "{}");
        assert_eq!(status["value"]["jocSparsePredictorRestart"], true);
        assert_eq!(invoke(&command, r#"{"enabled":false}"#)["ok"], true);
        assert!(!host.engine.lock().unwrap().joc_sparse_predictor_restart());
    }
}
impl Host {
    fn check_codec(&self, actual: &str) -> EngineResult<()> {
        if let Some(expected) = &self.compressed_codec {
            if actual != expected {
                return Err(format!("iOS source codec mismatch: declared {expected}, decoder {actual}"));
            }
        }
        Ok(())
    }
}
fn tracking_pose_changed(previous: Option<[f32;4]>, current: [f32;4]) -> bool {
    previous.is_none_or(|old| old != current && old != current.map(|v| -v))
}
fn reply(result: EngineResult<Value>) -> *mut c_char {
    let value = match result {
        Ok(v) => json!({"ok":true,"value":v}),
        Err(e) => json!({"ok":false,"error":e}),
    };
    CString::new(value.to_string()).unwrap().into_raw()
}
unsafe fn text<'a>(p: *const c_char) -> EngineResult<&'a str> {
    if p.is_null() {
        return Err("null string".into());
    }
    unsafe { CStr::from_ptr(p) }
        .to_str()
        .map_err(|e| e.to_string())
}
fn guarded(f: impl FnOnce() -> EngineResult<Value>) -> *mut c_char {
    reply(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
            .unwrap_or_else(|_| Err("native engine panic".into())),
    )
}
/// Route classification before an engine, decoder or PCM queue is created.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_output_device_profile(route:*const c_char)->*mut c_char {
    guarded(|| {
        let route:OutputRoute=serde_json::from_str(unsafe{text(route)?}).map_err(|e|e.to_string())?;
        let profile=route.profile();
        Ok(json!({"profile":profile.id(),"requiresNativeBinaural":profile==sda_native_renderer::output_device::Profile::SonyWh1000Xm5}))
    })
}

#[cfg(test)]
mod output_device_tests {
    use super::*;
    #[test]
    fn output_device_route_is_classified_without_opening_or_analysing_audio() {
        for (uid,bound_uid,bluetooth,expected) in [("a","a",true,true),("a","a",false,false),
            ("b","a",true,false),("a","",true,false),("","",true,false)] {
            let arg=CString::new(json!({"uid":uid,"boundUid":bound_uid,"profile":"sony-wh1000xm5-broad-v1","bluetoothA2dp":bluetooth}).to_string()).unwrap();
            let pointer=unsafe{sda_ios_output_device_profile(arg.as_ptr())};
            let reply:Value=serde_json::from_str(unsafe{CStr::from_ptr(pointer)}.to_str().unwrap()).unwrap();
            unsafe{sda_ios_string_free(pointer)};
            assert_eq!(reply["ok"],true);assert_eq!(reply["value"]["requiresNativeBinaural"],expected);
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_string_free(p: *mut c_char) {
    if !p.is_null() {
        drop(unsafe { CString::from_raw(p) });
    }
}
/// Read a bounded source-file loudness scalar from MP4 metadata only. The
/// returned JSON is a number or `null`; this does not decode PCM or persist data.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_mp4_programme_loudness(
    path: *const c_char,
    codec: *const c_char,
) -> *mut c_char {
    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<f64> {
        if path.is_null() || codec.is_null() {
            return None;
        }
        let path = unsafe { text(path).ok()? };
        let codec = unsafe { text(codec).ok()? };
        if !matches!(codec, "mha1" | "mhm1" | "mpegh" | "av3a" | "ac-4" | "ac4") {
            return None;
        }
        crate::mp4_extract::programme_loudness(std::path::Path::new(path), codec)
    }))
    .unwrap_or(None);
    let text = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
    CString::new(text)
        .unwrap_or_else(|_| CString::new("null").unwrap())
        .into_raw()
}
/// Validate response data using the playback loader without starting audio.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_validate_hrtf(path: *const c_char) -> *mut c_char {
    guarded(|| {
        let set = NativeHrtfSetFacade::load_calibrated(std::path::Path::new(unsafe { text(path)? }))?;
        drop(set);
        Ok(json!({"validated":true}))
    })
}
/// Prepare and persist diffuse-field coefficients while importing a personal
/// HRTF. Playback subsequently only reads and applies the stored coefficients.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_prepare_hrtf_diffuse_field(
    path: *const c_char,
) -> *mut c_char {
    guarded(|| {
        NativeHrtfSetFacade::write_precomputed_diffuse_field_filter(std::path::Path::new(
            unsafe { text(path)? },
        ))?;
        Ok(json!({"prepared":true}))
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_create(
    config: *const c_char,
    hrtf: *const c_char,
    error: *mut *mut c_char,
) -> *mut std::ffi::c_void {
    let result =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> EngineResult<Host> {
            let source: IosEngineConfig =
                serde_json::from_str(unsafe { text(config)? }).map_err(|e| e.to_string())?;
            let config = source.engine;
            if config.sample_rate != 48000 || config.output_channels != 2 {
                return Err("iOS requires 48 kHz stereo".into());
            }
            let mut engine = MobileEngine::new(config, None)?;
            if let Some(codec) = &source.source_codec { engine.select_compressed_codec(codec)?; }
            engine.set_output_device_profile(source.output_device_profile.unwrap_or_default())?;
            if let Some(id)=source.headphone_service {engine.connect_headphone_service(id)?;}
            engine.load_hrtf(unsafe { text(hrtf)? })?;
            let output = Arc::new(PullOutput::default());
            engine.start(output.clone())?;
            let start = Instant::now();
            while output.state.get().is_none() {
                if start.elapsed() > Duration::from_secs(5) {
                    engine.stop();
                    return Err("output attachment timed out".into());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Host {
                compressed_codec: source.source_codec,
                last_tracking_pose: Mutex::new(None),
                orientation: Mutex::new(Default::default()),
                alac: Mutex::new(Default::default()),
                engine: Mutex::new(engine),
                output,
            })
        }))
        .unwrap_or_else(|_| Err("native initialization panic".into()));
    match result {
        Ok(host) => Box::into_raw(Box::new(host)).cast(),
        Err(e) => {
            if !error.is_null() {
                unsafe {
                    *error = reply(Err(e));
                }
            }
            std::ptr::null_mut()
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_command(
    p: *mut std::ffi::c_void,
    op: *const c_char,
    args: *const c_char,
) -> *mut c_char {
    guarded(|| {
        let host = unsafe { (p as *mut Host).as_ref() }.ok_or("engine unavailable")?;
        let mut e = host.engine.lock().map_err(|_| "engine poisoned")?;
        let a: Value = serde_json::from_str(unsafe { text(args)? }).map_err(|e| e.to_string())?;
        let str_arg =
            |k: &str| -> EngineResult<&str> { a[k].as_str().ok_or_else(|| format!("missing {k}")) };
        let number = |k: &str| -> EngineResult<f32> {
            a[k].as_f64()
                .filter(|v| v.is_finite())
                .map(|v| v as f32)
                .ok_or_else(|| format!("invalid {k}"))
        };
        let boolean = |k: &str| -> EngineResult<bool> {
            a[k].as_bool().ok_or_else(|| format!("missing {k}"))
        };
        match unsafe { text(op)? } {
            "trackingProviderReset" => {
                e.reset_tracking_prediction()?;
                *host.last_tracking_pose.lock().map_err(|_| "pose cache poisoned")? = None;
                *host.orientation.lock().map_err(|_| "orientation poisoned")? = Default::default();
                return Ok(Value::Null);
            }
            "trackingProvider" => {
                let pose = host.orientation.lock().map_err(|_| "orientation poisoned")?
                    .process_quaternion([number("x")? as f64, number("y")? as f64, number("z")? as f64, number("w")? as f64]);
                if let Some(q) = pose {
                    // Desktop rendering is yaw-only. Apply the shared helper
                    // output directly; no JS polling or second filter stage.
                    let norm = (q.z * q.z + q.w * q.w).sqrt();
                    if norm > 1e-9 {
                        let orientation = [0.0, 0.0, (q.z / norm) as f32, (q.w / norm) as f32];
                        let mut last = host.last_tracking_pose.lock().map_err(|_| "pose cache poisoned")?;
                        if let (Some(age),Some(latency))=(a["sampleAge"].as_f64(),a["outputLatency"].as_f64()) {
                            e.set_tracked_head_orientation(orientation,age,latency)?;
                            *last=Some(orientation);
                        } else if tracking_pose_changed(*last, orientation) {
                            e.set_head_orientation(orientation)?;
                            *last = Some(orientation);
                        }
                    }
                }
                return Ok(pose.map(|q| json!([q.x,q.y,q.z,q.w])).unwrap_or(Value::Null));
            }
            "status" => {
                host.check_codec(e.codec_name())?;
                let mut status = serde_json::to_value(e.playback_status()).map_err(|e| e.to_string())?;
                status["sourceCodec"] = json!(e.codec_name());
                status["jocSparsePredictorRestart"] = json!(e.joc_sparse_predictor_restart());
                status["rendererConfiguration"] = json!(e.config());
                status["rendererRevision"] = json!(sda_native_renderer::BUILD_REVISION);
                status["spatialBalanceAlgorithm"] = json!(sda_native_renderer::SPATIAL_BALANCE_ALGORITHM);
                status["liveLoudnessDucking"] = json!(false);
                status["accelerators"] = sda_native_renderer::spectral_accelerator::status();
                status["fftBackend"] = json!(if cfg!(target_vendor = "apple") { "Accelerate with RustFFT fallback" } else { "RustFFT" });
                if let Some((_, telemetry)) = host.output.state.get() {
                    let device=telemetry.output_device_profiles.load(Ordering::Acquire);
                    use sda_native_renderer::output_device::Profile;
                    let label=|code|if code==2{"sdaheadphone"}else{Profile::from_code(code).id()};
                    status["outputDeviceCompensation"]=json!({"current":label(device as u8),
                        "target":label((device>>8) as u8),"active":device&(1<<16)!=0,
                        "currentRevision":telemetry.output_device_current_revision.load(Ordering::Acquire),
                        "targetRevision":telemetry.output_device_target_revision.load(Ordering::Acquire)});
                    let (blocks, total, maximum) = telemetry.render_timing();
                    status["callbackMissingFrames"] = json!(telemetry.callback_missing_frames());
                    status["renderBlocks"] = json!(blocks);
                    status["renderTotalMicros"] = json!(total);
                    status["renderMaxMicros"] = json!(maximum);
                    status["renderWorstStagesMicros"] = json!(telemetry.worst_stage_micros());
                }
                return Ok(status)
            }
            "objects" => {
                return serde_json::to_value(e.object_snapshot()).map_err(|e| e.to_string())
            }
            "pause" => e.set_paused(boolean("paused")?)?,
            "outputDeviceProfile" => {
                let profile:sda_native_renderer::output_device::Profile=serde_json::from_value(a["profile"].clone()).map_err(|e|e.to_string())?;
                e.set_output_device_profile(profile)?;
                return Ok(json!({"requestedProfile":profile.id(),"nativeAccepted":true}));
            }
            "volume" => e.set_volume(number("volume")?)?,
            "masterPreamp" => e.set_master_preamp_db(number("gainDb")?)?,
            "spatialLayerGain" => e.set_spatial_layer_gain_db(number("gainDb")?)?,
            "listeningProfile" => e.set_listening_profile(str_arg("json")?)?,
            "spatialEnhancement" => e.set_spatial_enhancement(boolean("enabled")?)?,
            "appleLoudness" => e.set_apple_loudness(boolean("enabled")?)?,
            "jocSparsePredictorRestart" => e.set_joc_sparse_predictor_restart(boolean("enabled")?)?,
            "balance" => e.set_volume_balance(boolean("enabled")?)?,
            "measured" => e.set_measured_loudness(str_arg("json")?)?,
            "programmeLoudness" => {
                if let Some(lufs)=a.get("lufs").and_then(Value::as_f64) {
                    e.set_programme_loudness(Some(lufs))?;
                } else {
                    let codec=str_arg("codec")?;
                    if !matches!(codec,"ac3"|"eac3"|"ac4"|"av3a"|"truehd"|"mlpa"|"alac"|"mpegh") {
                        return Err(format!("unsupported programme loudness codec: {codec}"));
                    }
                    let lufs=crate::mp4_extract::programme_loudness(std::path::Path::new(str_arg("path")?),codec);
                    e.set_programme_loudness(lufs)?;
                }
            },
            "mpeghNormalizeBegin" => e.mpegh_decoder.as_mut().ok_or("MPEG-H source is not open")?.begin_normalization()?,
            "mpeghNormalizeEnd" => {
                let measurement = e.mpegh_decoder.as_mut().ok_or("MPEG-H source is not open")?.finish_normalization()?;
                // The public balance sees the calibrated reference, so enabling
                // it cannot apply the source attenuation a second time.
                e.balance.set_fresh_complete(measurement)?;
                return serde_json::to_value(e.mpegh_decoder.as_ref().unwrap().normalization()).map_err(|e|e.to_string());
            },
            "mpeghNormalized" => {
                let reference: mpegh::SourceNormalization=serde_json::from_str(str_arg("json")?).map_err(|e|e.to_string())?;
                let measurement=e.mpegh_decoder.as_mut().ok_or("MPEG-H source is not open")?.use_normalization(reference)?;
                e.balance.set_fresh_complete(measurement)?;
            },
            "loudness" => return Ok(json!(e.complete_loudness_json())),
            "yaw" => e.set_head_yaw_degrees(number("degrees")?)?,
            "pose" => e.set_head_orientation([number("x")?, number("y")?, number("z")?, number("w")?])?,
            "resetPose" => {
                e.reset_head_pose()?;
                *host.last_tracking_pose.lock().map_err(|_| "pose cache poisoned")? = None;
            }
            "near" => e.set_near_field(boolean("enabled")?, number("scale")?)?,
            "room" => e.set_room(str_arg("path")?)?,
            "binaural" => e.set_binaural_enabled(boolean("enabled")?)?,
            "rendering" => e.set_object_rendering(boolean("direct")?, boolean("directional")?)?,
            "spatialCueGain" => e.set_spatial_cue_gain(str_arg("path")?, number("gain")?)?,
            "referenceMonitor" => e.set_reference_monitor(str_arg("path")?, str_arg("id")?, number("gain")?)?,
            "preset" => e.set_hrtf_preset(
                str_arg("path")?,
                number("wet")?,
                boolean("direct")?,
                boolean("directional")?,
            )?,
            "codec" => {
                let codec = str_arg("codec")?;
                host.check_codec(codec)?;
                e.select_compressed_codec(codec)?;
            },
            "sdar" => {
                host.check_codec("sdar")?;
                let temp=a.get("tempRoot").and_then(Value::as_str);
                return Ok(json!(e.open_sdar(str_arg("path")?,temp)?));
            }
            "sdarInfo" => { return Ok(e.sdar_info()); }
            "pullSdar" => {
                let (frames,eof)=e.pull_sdar(4096)?;return Ok(json!({"frames":frames,"eof":eof}));
            }
            "openIndexed" => {
                let codec=str_arg("codec")?;host.check_codec(codec)?;
                let duration=e.open_packet_file(str_arg("path")?,codec)?;
                return Ok(json!({"durationMs":duration,"seekable":true}));
            }
            "pullIndexed" => {
                let (frames,eof)=e.pull_packet_file(4096)?;
                return Ok(json!({"frames":frames,"eof":eof,"bytes":e.compressed_input_bytes}));
            }
            "seek" => {
                let ms=a.get("positionMs").and_then(Value::as_f64).filter(|n|n.is_finite()&&*n>=0.).ok_or("invalid seek time")?;
                if let Some(origin)=a.get("originSample").and_then(Value::as_u64){
                    e.seek_stream(origin,(ms*48.)as u64)?;
                    *host.alac.lock().map_err(|_| "ALAC adapter poisoned")?=Default::default();
                }else{e.seek(ms as u64)?;}
                return Ok(json!({"positionMs":ms}));
            }
            "mp3" => {
                host.check_codec("mp3")?;
                e.open_mp3(str_arg("path")?)?;
            }
            "pullMp3" => {
                let (frames, eof) = e.pull_mp3(4096)?;
                return Ok(json!({"frames":frames,"eof":eof}));
            }
            "mpegh" => { host.check_codec("mpegh")?; e.open_mpegh()?; },
            "finish" => {
                host.check_codec(e.codec_name())?;
                return serde_json::to_value(e.finish()?).map_err(|e| e.to_string());
            },
            other => return Err(format!("unknown command {other}")),
        }
        Ok(Value::Null)
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_feed(
    p: *mut std::ffi::c_void,
    bytes: *const u8,
    len: usize,
) -> *mut c_char {
    guarded(|| {
        if bytes.is_null() || len > 1024 * 1024 {
            return Err("invalid feed buffer".into());
        }
        let host = unsafe { (p as *mut Host).as_ref() }.ok_or("engine unavailable")?;
        let mut e = host.engine.lock().map_err(|_| "engine poisoned")?;
        host.check_codec(e.codec_name())?;
        let decoded = e.feed(unsafe { std::slice::from_raw_parts(bytes, len) })?;
        host.check_codec(e.codec_name())?;
        serde_json::to_value(decoded)
            .map_err(|e| e.to_string())
    })
}
fn pull(output: &PullOutput, left: &mut [f32], right: &mut [f32]) -> usize {
    left.fill(0.0);
    right.fill(0.0);
    let Some((fifo, t)) = output.state.get() else {
        return 0;
    };
    fifo.apply_flush_from_consumer();
    let enabled = t.callback_output_enabled.load(Ordering::Acquire)
        && !t.shutdown_requested.load(Ordering::Acquire);
    let started = Instant::now();
    let mut popped = 0;
    if enabled {
        let mut scratch = [0.0_f32; 1024];
        for offset in (0..left.len()).step_by(512) {
            let n = (left.len() - offset).min(512);
            let count = fifo.pop_into_f32(&mut scratch[..n * 2], 2);
            for i in 0..n {
                left[offset + i] = scratch[i * 2];
                right[offset + i] = scratch[i * 2 + 1];
            }
            popped += count;
        }
    }
    sda_native_renderer::record_callback(t, started, left.len(), popped, enabled);
    popped
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_render(
    p: *mut std::ffi::c_void,
    left: *mut f32,
    right: *mut f32,
    frames: usize,
) {
    if p.is_null() || left.is_null() || right.is_null() || frames > 131072 {
        return;
    }
    let host = unsafe { &*(p as *const Host) };
    pull(
        &host.output,
        unsafe { std::slice::from_raw_parts_mut(left, frames) },
        unsafe { std::slice::from_raw_parts_mut(right, frames) },
    );
}
#[no_mangle]
pub extern "C" fn sda_ios_acceleration_foreground(active: bool) {
    #[cfg(all(feature="ios-host",target_os="ios"))]
    sda_native_renderer::spectral_accelerator::set_apple_foreground(active);
    #[cfg(not(all(feature="ios-host",target_os="ios")))] let _=active;
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_close(p: *mut std::ffi::c_void) {
    if !p.is_null() {
        #[cfg(all(feature="ios-host",target_os="ios"))]
        sda_native_renderer::spectral_accelerator::reset_apple_session();
        let host = unsafe { Box::from_raw(p as *mut Host) };
        if let Ok(mut engine) = host.engine.lock() {
            engine.stop();
        };
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn tracking_pose_updates_skip_stationary_and_equivalent_quaternions() {
        let zero = [0.0, 0.0, 0.0, 1.0];
        assert!(super::tracking_pose_changed(None, zero));
        assert!(!super::tracking_pose_changed(Some(zero), zero));
        assert!(!super::tracking_pose_changed(Some(zero), [0.0, 0.0, 0.0, -1.0]));
        assert!(super::tracking_pose_changed(Some(zero), [0.0, 0.0, 0.1, 0.995]));
    }
    use super::*;
    #[test]
    fn compressed_codec_hint_crosses_ios_c_boundary() {
        let host=Box::new(Host {
            compressed_codec: None,
            last_tracking_pose:Mutex::new(None),orientation:Mutex::new(Default::default()),
            alac:Mutex::new(Default::default()),engine:Mutex::new(MobileEngine::new(EngineConfig::default(),None).unwrap()),
            output:Arc::new(PullOutput::default()),
        });
        let pointer=Box::into_raw(host).cast::<std::ffi::c_void>();
        struct Cleanup(*mut std::ffi::c_void);
        impl Drop for Cleanup {fn drop(&mut self){unsafe{sda_ios_close(self.0)}}}
        let _cleanup=Cleanup(pointer);
        let read=|reply:*mut c_char| {
            assert!(!reply.is_null());
            let text=unsafe{CStr::from_ptr(reply)}.to_string_lossy().into_owned();
            unsafe{sda_ios_string_free(reply)};
            serde_json::from_str::<Value>(&text).unwrap()
        };
        let op=CString::new("codec").unwrap();let args=CString::new(r#"{"codec":"eac3"}"#).unwrap();
        assert_eq!(read(unsafe{sda_ios_command(pointer,op.as_ptr(),args.as_ptr())})["ok"],true);
        let bytes=std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"),"/../../harletty-bridge/harletty/tests/fixtures/joc_atmos_1s.eac3")).unwrap();
        let fed=read(unsafe{sda_ios_feed(pointer,bytes.as_ptr(),bytes.len())});
        assert_eq!(fed["ok"],true);assert_eq!(fed["value"]["codec"],"eac3");
        assert!(fed["value"]["framesPushed"].as_u64().unwrap()>0);
        assert!(fed["value"]["samplePos"].as_u64().unwrap()>0);
        let status=CString::new("status").unwrap();let empty=CString::new("{}").unwrap();
        let state=read(unsafe{sda_ios_command(pointer,status.as_ptr(),empty.as_ptr())});
        assert_eq!(state["value"]["sourceCodec"],"eac3");
        assert!(state["value"]["decodedSamplePos"].as_u64().unwrap()>0);
    }
    #[test]
    fn callback_preserves_stereo_pause_flush_and_clock() {
        let out = PullOutput::default();
        let fifo = Arc::new(stereo_fifo::StereoFifo::new(2048));
        let t = Arc::new(RuntimeTelemetry::default());
        out.state.set((fifo.clone(), t.clone())).ok().unwrap();
        let mut l = [9.; 700];
        let mut r = [9.; 700];
        fifo.push(&[0.2, -0.3, 0.4, -0.5]);
        assert_eq!(pull(&out, &mut l, &mut r), 0);
        assert_eq!(fifo.available_read(), 2);
        assert_eq!(l, [0.; 700]);
        t.callback_output_enabled.store(true, Ordering::Release);
        assert_eq!(pull(&out, &mut l, &mut r), 2);
        assert_eq!(&l[..3], &[0.2, 0.4, 0.]);
        assert_eq!(&r[..3], &[-0.3, -0.5, 0.]);
        assert_eq!(t.callback_consumed_sample_pos.load(Ordering::Acquire), 2);
        fifo.push(&[0.9, 0.8]);
        let epoch = fifo.clear_from_producer();
        assert_eq!(pull(&out, &mut l, &mut r), 0);
        assert!(fifo.flush_acknowledged(epoch));
        assert_eq!(l, [0.; 700]);
    }
    #[test]
    fn personal_hrtf_validation_uses_playback_loader_without_audio() {
        let directory = std::env::temp_dir().join(format!("sda-ios-personal-validation-{}",std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("hrtf-set.json");
        let packed: Vec<u8> = [0.2_f32,0.,0.,0.,0.1,0.,0.,0.].into_iter().flat_map(f32::to_le_bytes).collect();
        std::fs::write(directory.join("ir.f32"), &packed).unwrap();
        let positions: Vec<Value> = (0..8).map(|i| json!({"azimuth":i as f32*45.,"elevation":0.,"dry":"ir.f32","wet":"ir.f32"})).collect();
        std::fs::write(&path,json!({"schemaVersion":2,"personalSofaVersion":1,"sampleRate":48000,"completeSubject":true,
            "subjectId":format!("personal-{}","a".repeat(64)),"processing":{"calibrated":false,"preserveMeasurements":true},"positions":positions}).to_string()).unwrap();
        let cpath=CString::new(path.to_str().unwrap()).unwrap();
        for (input,expected) in [(cpath.as_ptr(),true),(std::ptr::null(),false)] {
            let response=unsafe{sda_ios_validate_hrtf(input)};
            assert!(!response.is_null());
            let reply:Value=serde_json::from_str(unsafe{CStr::from_ptr(response)}.to_str().unwrap()).unwrap();
            unsafe{sda_ios_string_free(response)};
            assert_eq!(reply["ok"],expected,"{reply}");
        }
        assert_eq!(std::fs::read(directory.join("ir.f32")).unwrap(),packed);
        std::fs::write(&path,b"corrupt").unwrap();
        let response=unsafe{sda_ios_validate_hrtf(cpath.as_ptr())};
        let reply:Value=serde_json::from_str(unsafe{CStr::from_ptr(response)}.to_str().unwrap()).unwrap();
        unsafe{sda_ios_string_free(response)};assert_eq!(reply["ok"],false);
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn cue_and_reference_c_abi_prepare_both_diffuse_field_banks() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let hrtf = CString::new(
            root.join("assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json")
                .to_string_lossy()
                .as_ref(),
        )
        .unwrap();
        let layout = CString::new("7.1.4").unwrap();
        let reference_id =
            CString::new(sda_native_renderer::reference_room::ID).unwrap();
        let invalid = CString::new(
            root.join("assets/hrtf/missing-diffuse-field-test/hrtf-set.json")
                .to_string_lossy()
                .as_ref(),
        )
        .unwrap();
        let read_reply = |pointer: *mut c_char| {
            assert!(!pointer.is_null());
            let value: Value =
                serde_json::from_str(unsafe { CStr::from_ptr(pointer) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(pointer) };
            value
        };
        for (diffuse_field, per_source_diffuse_field) in
            [(false, false), (true, false), (true, true)]
        {
            let mut error = std::ptr::null_mut();
            let update = unsafe {
                sda_ios_prepare_cues(
                    hrtf.as_ptr(),
                    layout.as_ptr(),
                    0.5011872,
                    diffuse_field,
                    per_source_diffuse_field,
                    &mut error,
                )
            };
            assert!(
                !update.is_null(),
                "cue preparation rejected diffuse={diffuse_field}, per_source={per_source_diffuse_field}"
            );
            assert!(error.is_null());
            unsafe { sda_ios_free_cues(update) };

            let mut error = std::ptr::null_mut();
            let update = unsafe {
                sda_ios_prepare_reference(
                    hrtf.as_ptr(),
                    layout.as_ptr(),
                    reference_id.as_ptr(),
                    0.5011872,
                    diffuse_field,
                    per_source_diffuse_field,
                    &mut error,
                )
            };
            assert!(
                !update.is_null(),
                "reference preparation rejected diffuse={diffuse_field}, per_source={per_source_diffuse_field}"
            );
            assert!(error.is_null());
            unsafe { sda_ios_free_cues(update) };
        }

        for (path, layout_pointer) in [
            (invalid.as_ptr(), layout.as_ptr()),
            (std::ptr::null(), layout.as_ptr()),
        ] {
            let mut error = std::ptr::null_mut();
            let update = unsafe {
                sda_ios_prepare_cues(
                    path,
                    layout_pointer,
                    0.5011872,
                    true,
                    true,
                    &mut error,
                )
            };
            assert!(update.is_null());
            let reply = read_reply(error);
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(reply["error"].as_str().is_some_and(|text| !text.is_empty()));
        }
        let mut error = std::ptr::null_mut();
        let update = unsafe {
            sda_ios_prepare_reference(
                invalid.as_ptr(),
                layout.as_ptr(),
                reference_id.as_ptr(),
                0.5011872,
                true,
                true,
                &mut error,
            )
        };
        assert!(update.is_null());
        let reply = read_reply(error);
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().is_some_and(|text| !text.is_empty()));
    }
    #[test]
    fn personal_hrtf_c_abi_precomputes_and_validates_diffuse_field_coefficients() {
        let directory = std::env::temp_dir().join(format!(
            "sda-ios-personal-diffuse-field-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("hrtf-set.json");
        let packed: Vec<u8> = [0.2_f32, 0.0, 0.0, 0.0, 0.1, 0.0, 0.0, 0.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        std::fs::write(directory.join("ir.f32"), &packed).unwrap();
        let positions: Vec<Value> = (0..8)
            .map(|index| {
                json!({
                    "azimuth": index as f32 * 45.0,
                    "elevation": 0.0,
                    "dry": "ir.f32",
                    "wet": "ir.f32"
                })
            })
            .collect();
        std::fs::write(
            &path,
            json!({
                "schemaVersion": 2,
                "personalSofaVersion": 1,
                "sampleRate": 48000,
                "completeSubject": true,
                "subjectId": format!("personal-{}", "a".repeat(64)),
                "processing": {
                    "calibrated": false,
                    "preserveMeasurements": true
                },
                "positions": positions
            })
            .to_string(),
        )
        .unwrap();
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        let read_reply = |pointer: *mut c_char| {
            assert!(!pointer.is_null());
            let value: Value =
                serde_json::from_str(unsafe { CStr::from_ptr(pointer) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(pointer) };
            value
        };

        let reply = read_reply(unsafe { sda_ios_prepare_hrtf_diffuse_field(cpath.as_ptr()) });
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["value"]["prepared"], true);
        let prepared = std::fs::read(&path).unwrap();
        let manifest: Value = serde_json::from_slice(&prepared).unwrap();
        let processing = &manifest["processing"];
        assert_eq!(processing["diffuseField"]["preparation"], "sda-hdf-dtf-v1");
        assert_eq!(processing["diffuseField"]["method"], "sda-hdf-dtf-v1");
        assert_eq!(processing["diffuseField"]["perEar"], true);
        let filter = &processing["diffuseFieldFilter"];
        assert_eq!(filter["schemaVersion"], 1);
        assert_eq!(filter["method"], "sda-hdf-dtf-v1");
        assert_eq!(filter["sampleRate"], 48000);
        assert_eq!(filter["taps"], 257);
        assert_eq!(filter["left"].as_array().unwrap().len(), 257);
        assert_eq!(filter["right"].as_array().unwrap().len(), 257);
        assert!(filter["left"]
            .as_array()
            .unwrap()
            .iter()
            .chain(filter["right"].as_array().unwrap())
            .all(|tap| tap.as_f64().is_some_and(f64::is_finite)));
        for digest in ["sourceSha256", "filterSha256"] {
            assert!(filter[digest]
                .as_str()
                .is_some_and(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())));
        }
        assert_eq!(
            read_reply(unsafe { sda_ios_validate_hrtf(cpath.as_ptr()) })["ok"],
            true
        );
        // Re-exporting the same profile is deterministic and keeps the source
        // samples untouched.
        assert_eq!(
            read_reply(unsafe { sda_ios_prepare_hrtf_diffuse_field(cpath.as_ptr()) })["ok"],
            true
        );
        assert_eq!(std::fs::read(&path).unwrap(), prepared);
        assert_eq!(std::fs::read(directory.join("ir.f32")).unwrap(), packed);

        let missing = directory.join("missing/hrtf-set.json");
        let missing = CString::new(missing.to_str().unwrap()).unwrap();
        for input in [missing.as_ptr(), std::ptr::null()] {
            let reply = read_reply(unsafe { sda_ios_prepare_hrtf_diffuse_field(input) });
            assert_eq!(reply["ok"], false, "{reply}");
            assert!(reply["error"].as_str().is_some_and(|text| !text.is_empty()));
        }
        let invalid_path = directory.join("invalid-hrtf-set.json");
        std::fs::write(&invalid_path, b"{}").unwrap();
        let invalid = CString::new(invalid_path.to_str().unwrap()).unwrap();
        let reply = read_reply(unsafe { sda_ios_prepare_hrtf_diffuse_field(invalid.as_ptr()) });
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(std::fs::read(&invalid_path).unwrap(), b"{}");
        std::fs::remove_dir_all(directory).unwrap();
    }
    #[test]
    fn null_commands_return_owned_error_json() {
        let p =
            unsafe { sda_ios_command(std::ptr::null_mut(), c"status".as_ptr(), c"{}".as_ptr()) };
        let s = unsafe { CStr::from_ptr(p) }.to_str().unwrap();
        assert!(s.contains("engine unavailable"));
        unsafe {
            sda_ios_string_free(p);
        }
    }
    #[test]
    fn compressed_tones_reach_stereo_callback_and_preset_keeps_clock() {
        unsafe fn value(p: *mut c_char) -> Value {
            let result: Value =
                serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(p) };
            assert_eq!(result["ok"], true, "{result}");
            result["value"].clone()
        }
        unsafe fn command(h: *mut std::ffi::c_void, op: &str, args: Value) -> Value {
            let op = CString::new(op).unwrap();
            let args = CString::new(args.to_string()).unwrap();
            unsafe { value(sda_ios_command(h, op.as_ptr(), args.as_ptr())) }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let path = root.join("apps/web/public/hrtf-dense/hrtf-set.json");
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let config = CString::new(json!({"sampleRate":48000,"outputChannels":2,"layout":"7.1.4","sourceCodec":"eac3","directObjectHrtf":true,"directionalHrtf":true}).to_string()).unwrap();
        let mut error = std::ptr::null_mut();
        let h = unsafe { sda_ios_create(config.as_ptr(), path.as_ptr(), &mut error) };
        if h.is_null() {
            unsafe { value(error) };
            panic!("create failed");
        }
        // RAII closes only after the simulated callback has stopped.
        struct Close(*mut std::ffi::c_void);
        impl Drop for Close {
            fn drop(&mut self) {
                unsafe { sda_ios_close(self.0) };
            }
        }
        let _close = Close(h);
        assert_eq!(unsafe { command(h, "status", json!({})) }["sourceCodec"], "eac3", "container codec must be selected during engine creation, before callbacks/feed");
        let op = CString::new("codec").unwrap();
        let wrong = CString::new(r#"{"codec":"truehd"}"#).unwrap();
        let reply = unsafe { sda_ios_command(h, op.as_ptr(), wrong.as_ptr()) };
        let rejected: Value = serde_json::from_str(unsafe { CStr::from_ptr(reply) }.to_str().unwrap()).unwrap();
        unsafe { sda_ios_string_free(reply) };
        assert_eq!(rejected["ok"], false);
        assert!(rejected["error"].as_str().unwrap().contains("source codec mismatch"));
        assert_eq!(unsafe { command(h, "status", json!({})) }["sourceCodec"], "eac3");
        let bytes = include_bytes!("../tests/fixtures/ios-stereo-tones.eac3");
        // A future source reset must not silently reopen automatic detection.
        let host = unsafe { &*(h as *const Host) };
        host.engine.lock().unwrap().reset_source_state();
        let reply = unsafe { sda_ios_feed(h, bytes.as_ptr(), 4) };
        let blocked: Value = serde_json::from_str(unsafe { CStr::from_ptr(reply) }.to_str().unwrap()).unwrap();
        unsafe { sda_ios_string_free(reply) };
        assert_eq!(blocked["ok"], false);
        assert!(blocked["error"].as_str().unwrap().contains("source codec mismatch"));
        assert_eq!(host.engine.lock().unwrap().compressed_input_bytes, 0);
        unsafe { command(h, "codec", json!({"codec":"eac3"})) };
        for bytes in bytes.chunks(4096) {
            let result = unsafe { value(sda_ios_feed(h, bytes.as_ptr(), bytes.len())) };
            assert_eq!(result["errors"], json!([]));
        }
        unsafe { command(h, "finish", json!({})) };
        let decoded = unsafe { command(h, "status", json!({})) }["decodedSamplePos"]
            .as_u64()
            .unwrap();
        assert!(decoded >= 46080, "decoded={decoded}");
        let mut left = [0f32; 1024];
        let mut right = [0f32; 1024];
        let mut energy = 0f64;
        let mut difference = 0f64;
        let mut switched = false;
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut previous = 0;
        loop {
            unsafe { sda_ios_render(h, left.as_mut_ptr(), right.as_mut_ptr(), left.len()) };
            for (l, r) in left.iter().zip(&right) {
                assert!(l.is_finite() && r.is_finite());
                energy += (*l as f64).powi(2) + (*r as f64).powi(2);
                difference += (*l as f64 - *r as f64).powi(2);
            }
            let status = unsafe { command(h, "status", json!({})) };
            let clock = status["consumedSamplePos"].as_u64().unwrap();
            assert!(clock >= previous);
            previous = clock;
            if !switched && clock > 0 {
                unsafe {
                    command(
                        h,
                        "preset",
                        json!({"path":path.to_str().unwrap(),"wet":0.0,"direct":true,"directional":true}),
                    )
                };
                let cue_path = root.join("apps/mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json");
                let cue_path = CString::new(cue_path.to_str().unwrap()).unwrap();
                unsafe { command(h, "preset", json!({"path":cue_path.to_str().unwrap(),"wet":0.0,"direct":true,"directional":true})) };
                for gain in [1.0, 0.5011872, 0.25118864] {
                    let layout = CString::new("7.1.4").unwrap();
                    let mut error = std::ptr::null_mut();
                    let update = unsafe { sda_ios_prepare_cues(cue_path.as_ptr(), layout.as_ptr(), gain, false, false, &mut error) };
                    assert!(!update.is_null(), "cue preparation failed");
                    unsafe { value(sda_ios_apply_cues(h, update)); sda_ios_free_cues(update); }
                }
                let after = unsafe { command(h, "status", json!({})) };
                assert_eq!(after["decodedSamplePos"], decoded);
                assert_eq!(after["consumedSamplePos"], clock);
                switched = true;
            }
            if clock >= decoded {
                break;
            }
            assert!(Instant::now() < deadline, "callback stalled: {status}");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(switched && energy > 0.001 && difference > 0.001);
    }
    #[test]
    fn source_abi_preserves_pcm_and_subframe_metadata() {
        let bytes = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let expected = {
            let mut decoder = mpegh::MpeghDecoder::new().unwrap();
            decoder.push(bytes).unwrap(); decoder.flush().unwrap();
            let mut frames = vec![];
            while let Some(f) = decoder.next_frame() {
                frames.push(json!({"sampleRate":f.sample_rate,"samplePos":f.sample_pos,
                    "channels":f.channels,"labels":f.labels,"bedLabels":f.raw_bed_labels,
                    "objects":f.object_channels,"events":f.events}));
            }
            // Canonicalize through the same JSON boundary as the C ABI.
            serde_json::from_str::<Vec<Value>>(&serde_json::to_string(&frames).unwrap()).unwrap()
        };
        unsafe fn value(p: *mut c_char) -> Value {
            let v: Value = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(p); }
            assert_eq!(v["ok"],true,"{v}"); v["value"].clone()
        }
        unsafe {
            let mut error = std::ptr::null_mut();
            let host = sda_ios_sources_create(&mut error);
            assert!(!host.is_null()); assert!(error.is_null());
            struct Close(*mut std::ffi::c_void);
            impl Drop for Close { fn drop(&mut self) { unsafe { sda_ios_sources_close(self.0); } } }
            let _close = Close(host);
            drop(mpegh::MpeghDecoder::new_7_1_4().unwrap());
            let mut actual = vec![];
            for chunk in bytes.chunks(997) {
                value(sda_ios_sources_feed(host,chunk.as_ptr(),chunk.len(),false));
                loop {
                    let frame = value(sda_ios_sources_next(host));
                    if frame.is_null() { break; }
                    actual.push(frame);
                }
            }
            assert_eq!(value(sda_ios_sources_feed(host,std::ptr::null(),0,true))["queuedFrames"],0);
            assert!(actual == expected, "source PCM/OAM differs across chunk boundaries");
            assert!(actual.iter().all(|f| f["objects"].as_array().unwrap().len()==2));
            assert!(actual.iter().map(|f| f["events"].as_array().unwrap().len()).sum::<usize>() > 2);
            let p = sda_ios_sources_feed(host,std::ptr::null(),0,false);
            let rejected: Value = serde_json::from_str(CStr::from_ptr(p).to_str().unwrap()).unwrap();
            sda_ios_string_free(p); assert_eq!(rejected["ok"],false);
        }
    }

    #[test]
    fn speaker_abi_preserves_twelve_channel_interleaving_and_drains() {
        let bytes = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let expected = {
            let mut d = mpegh::MpeghDecoder::new_7_1_4().unwrap();
            d.use_playback_source_trim();
            d.push(bytes).unwrap(); d.flush().unwrap();
            let mut expected = vec![];
            while let Some(f) = d.next_frame() { for i in 0..f.channels[0].len() { for c in &f.channels { expected.push(c[i]); } } }
            expected
        };
        unsafe fn value(p: *mut c_char) -> Value {
            let v: Value = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
            unsafe { sda_ios_string_free(p); }
            assert_eq!(v["ok"], true, "{v}"); v["value"].clone()
        }
        unsafe {
            let mut error = std::ptr::null_mut();
            let h = sda_ios_speakers_create(&mut error);
            assert!(!h.is_null()); assert!(error.is_null());
            struct Close(*mut std::ffi::c_void);
            impl Drop for Close { fn drop(&mut self) { unsafe { sda_ios_speakers_close(self.0); } } }
            let _close = Close(h);
            let mut pcm = [0.0; 997*12]; let mut actual = vec![];
            for chunk in bytes.chunks(1024) {
                let result = value(sda_ios_speakers_feed(h,chunk.as_ptr(),chunk.len(),false));
                assert_eq!(result["channels"],12);
                loop {
                    let n = sda_ios_speakers_read(h,pcm.as_mut_ptr(),997);
                    if n == 0 { break; }
                    actual.extend_from_slice(&pcm[..n*12]);
                }
            }
            assert_eq!(value(sda_ios_speakers_feed(h,std::ptr::null(),0,true))["queuedFrames"],0);
            assert_eq!(actual,expected); assert!(!actual.is_empty());
            let host = &mut *h.cast::<SpeakerHost>();
            assert!(!host.events.is_empty());
            let first = host.events.front().unwrap().sample_pos;
            if first > 0 { assert_eq!(value(sda_ios_speakers_objects(h,first-1)),json!({})); }
            let objects = value(sda_ios_speakers_objects(h,first));
            assert_eq!(objects.as_object().unwrap().len(),2);
            assert!(objects.as_object().unwrap().values().all(|v| v["hasPos"]==true && v["samplePos"].as_u64().unwrap()<=first));
            let final_objects = value(sda_ios_speakers_objects(h,u64::MAX));
            assert_eq!(final_objects.as_object().unwrap().len(),2);
            assert!((*h.cast::<SpeakerHost>()).events.is_empty());
        }
    }

    #[test]
    fn speaker_full_track_balance_handles_silent_intro_from_first_audible_sample() {
        let mut meter = crate::balance::LoudnessMeter::speakers_7_1_4();
        let silence = vec![vec![0.0; 4800]; 12];
        for _ in 0..60 { meter.push(&silence); }
        // The old six-second queued-PCM gate releases here without a valid gain.
        assert_eq!(meter.integrated().blocks, 0);
        let loud: Vec<Vec<f32>> = (0..12).map(|_| (0..4800).map(|i| 0.8*(i as f32*std::f32::consts::TAU*1000.0/48000.0).sin()).collect()).collect();
        for _ in 0..40 { meter.push(&loud); }
        let m = meter.integrated();
        assert!(m.blocks < crate::balance::MIN_BLOCKS); // Complete short loud part is still valid.
        let gain = speaker_target_gain(false, &m);
        assert!(gain < 0.5);
        unsafe {
            let mut error = std::ptr::null_mut();
            let h = sda_ios_speakers_create(&mut error);
            assert!(!h.is_null());
            let text = CString::new(serde_json::to_string(&m).unwrap()).unwrap();
            let reply = sda_ios_speakers_measured(h,text.as_ptr());
            let response: Value = serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
            sda_ios_string_free(reply); assert_eq!(response["ok"],true);
            sda_ios_speakers_balance(h,true);
            let host = &mut *h.cast::<SpeakerHost>();
            host.pcm.extend(std::iter::repeat_n(0.0, 6*48000*12));
            host.pcm.extend(std::iter::repeat_n(0.8, 1024*12));
            let mut out = [0.0;1024*12];
            for _ in 0..(6*48000/1024) { assert_eq!(sda_ios_speakers_read(h,out.as_mut_ptr(),1024),1024); assert!(out.iter().all(|v| *v==0.0)); }
            let remaining_silence = 6*48000%1024;
            assert_eq!(sda_ios_speakers_read(h,out.as_mut_ptr(),1024),1024);
            assert_eq!(out[remaining_silence*12],0.8*gain);
            assert_eq!(out[1023*12],0.8*gain); // No loud first frame or startup ramp.
            // Repeated live/offline meter updates must not overwrite the whole-track gain.
            sda_ios_string_free(sda_ios_speakers_feed(h,std::ptr::null(),0,true));
            assert_eq!((*h.cast::<SpeakerHost>()).target_gain,gain);
            sda_ios_speakers_close(h);
        }
    }

    #[test]
    fn speaker_analysis_discards_pcm_and_objects_beyond_playback_backlog() {
        let bytes = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        unsafe {
            let mut error = std::ptr::null_mut();
            let h = sda_ios_speakers_create(&mut error);
            assert!(!h.is_null());
            sda_ios_speakers_measure_only(h);
            for _ in 0..10 {
                for chunk in bytes.chunks(1024) {
                    let p = sda_ios_speakers_feed(h,chunk.as_ptr(),chunk.len(),false);
                    let v: Value = serde_json::from_str(CStr::from_ptr(p).to_str().unwrap()).unwrap();
                    sda_ios_string_free(p); assert_eq!(v["ok"],true,"{v}");
                    assert_eq!(v["value"]["queuedFrames"],0);
                }
            }
            let host = &*h.cast::<SpeakerHost>();
            assert!(host.pcm.is_empty()); assert!(host.events.is_empty());
            assert!(host.meter.integrated().blocks > 80);
            sda_ios_speakers_close(h);
        }
    }

    #[test]
    fn speaker_balance_is_uniform_smooth_and_toggle_does_not_reset() {
        unsafe {
            let mut error = std::ptr::null_mut();
            let h = sda_ios_speakers_create(&mut error);
            assert!(!h.is_null());
            let host = &mut *h.cast::<SpeakerHost>();
            host.target_gain = 0.5;
            host.pcm.extend(std::iter::repeat_n(0.8, 1024*12));
            sda_ios_speakers_balance(h,true);
            let mut out = [0.0;1024*12];
            assert_eq!(sda_ios_speakers_read(h,out.as_mut_ptr(),1024),1024);
            for frame in out.chunks_exact(12) { assert!(frame.iter().all(|v| *v==frame[0])); }
            assert_eq!(out[0], 0.4);
            assert_eq!(out[1023*12], out[0]); // Balanced from sample zero, no loud startup ramp.
            let before = (*h.cast::<SpeakerHost>()).gain;
            sda_ios_speakers_balance(h,false);
            assert_eq!((*h.cast::<SpeakerHost>()).gain,before);
            (*h.cast::<SpeakerHost>()).pcm.extend(std::iter::repeat_n(0.8,12));
            assert_eq!(sda_ios_speakers_read(h,out.as_mut_ptr(),1),1);
            assert!(out[0]>before*0.8 && out[0]<=0.8,"optional balance bypass uses its normal smooth transition");
            sda_ios_speakers_close(h);
        }
    }

}

// Bounded non-realtime interleaved Float32 input; Swift owns decoding/resampling.
unsafe fn alac_samples(bytes: *const u8, len: usize) -> EngineResult<Vec<f32>> {
    if bytes.is_null() || len == 0 || len % 8 != 0 || len > 65536*4 { return Err("invalid ALAC PCM buffer".into()); }
    let bytes = unsafe { std::slice::from_raw_parts(bytes,len) };
    let pcm: Vec<f32> = bytes.chunks_exact(4).map(|v| f32::from_le_bytes(v.try_into().unwrap())).collect();
    if pcm.iter().any(|v| !v.is_finite()) { return Err("nonfinite ALAC PCM".into()); }
    Ok(pcm)
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_alac_feed(p: *mut std::ffi::c_void, bytes: *const u8, len: usize, upmix: bool) -> *mut c_char {
    guarded(|| {
        let host = unsafe { (p as *mut Host).as_ref() }.ok_or("engine unavailable")?;
        let pcm = unsafe { alac_samples(bytes,len)? };
        let mut e = host.engine.lock().map_err(|_| "engine poisoned")?;
        host.check_codec("alac")?;
        let mut adapter = host.alac.lock().map_err(|_| "ALAC adapter poisoned")?;
        for pcm in pcm.chunks(8192) {
            let frame = adapter.live_sda_frame(pcm,upmix,e.decoded_sample_pos())?;
            e.feed_alac_pcm(frame)?;
        }
        Ok(json!(true))
    })
}

// Separate speaker PCM ABI. Never enters MobileEngine, HRTF, room or stereo FIFO.
#[cfg(test)]
mod apple_loudness_tests {
    use super::*;
    fn norm_mp4(text:&[u8])->(std::path::PathBuf,std::path::PathBuf) {
        fn atom(kind:&[u8;4],body:&[u8])->Vec<u8> {
            let mut out=((body.len()+8)as u32).to_be_bytes().to_vec();
            out.extend_from_slice(kind);out.extend_from_slice(body);out
        }
        let mut mean=vec![0;4];mean.extend_from_slice(b"com.apple.iTunes");
        let mut name=vec![0;4];name.extend_from_slice(b"iTunNORM");
        let mut data=vec![0,0,0,1,0,0,0,0];data.extend_from_slice(text);
        let mut entry=atom(b"mean",&mean);entry.extend(atom(b"name",&name));entry.extend(atom(b"data",&data));
        let mut meta=vec![0;4];meta.extend(atom(b"ilst",&atom(b"----",&entry)));
        let mut file=atom(b"ftyp",b"isom");file.extend(atom(b"moov",&atom(b"udta",&atom(b"meta",&meta))));
        let dir=std::env::temp_dir().join(format!("sda-ios-programme-loudness-{}-{}",
            std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();let path=dir.join("tagged.mp4");std::fs::write(&path,&file).unwrap();
        (dir,path)
    }
    #[test]
    fn apple_loudness_speaker_output_has_no_global_makeup_and_is_balance_gated() {
        for alac in [false,true] {for balance in [false,true] {for apple in [false,true] {
            let h=unsafe {sda_ios_alac_speakers_create(false)};
            {
                let host=unsafe {&mut *h.cast::<SpeakerHost>()};
                if !alac {host.av3a_decoder=Some(sda_core::StreamingDecoder::new("av3a").unwrap());host.channels=12;}
                host.source_apple_loudness=Some(apple&&balance);
                host.target_gain=0.5;
                let source_trim=if apple&&balance {1.0}else{crate::source_trim::GAIN};
                host.pcm.extend(std::iter::repeat_n(0.02*source_trim,256*host.channels));
            }
            unsafe {sda_ios_speakers_balance(h,balance);sda_ios_speakers_apple_loudness(h,apple);}
            let mut output=vec![0.;256*12];let frames=unsafe {sda_ios_speakers_read(h,output.as_mut_ptr(),256)};
            assert_eq!(frames,256);
            let source_trim=if apple&&balance {1.0}else{crate::source_trim::GAIN};
            let ratio=if balance {0.5}else{1.};
            assert!((output[0]-0.02*source_trim*ratio).abs()<1e-7,"alac={alac} balance={balance} apple={apple}");
            unsafe {sda_ios_speakers_close(h)};
        }}}
    }
    #[test]
    fn alac_speaker_apple_toggle_does_not_change_source_trim_mid_track() {
        unsafe {
            let h=sda_ios_alac_speakers_create(false);
            let mut input=Vec::new();
            for _ in 0..8 {input.extend_from_slice(&0.25_f32.to_le_bytes());input.extend_from_slice(&(-0.25_f32).to_le_bytes());}
            sda_ios_speakers_balance(h,true);
            let feed=sda_ios_alac_speakers_feed(h,input.as_ptr().cast(),input.len(),false);
            let result:Value=serde_json::from_str(CStr::from_ptr(feed).to_str().unwrap()).unwrap();
            sda_ios_string_free(feed);
            assert_eq!(result["ok"],true);
            let host=&mut *h.cast::<SpeakerHost>();
            assert_eq!(host.source_apple_loudness,Some(false));
            let mut first=[0.0_f32;2];
            assert_eq!(sda_ios_speakers_read(h,first.as_mut_ptr(),1),1);
            assert!((first[0]-0.25*crate::source_trim::GAIN).abs()<1e-7);

            sda_ios_speakers_apple_loudness(h,true);
            let feed=sda_ios_alac_speakers_feed(h,input.as_ptr().cast(),input.len(),false);
            let result:Value=serde_json::from_str(CStr::from_ptr(feed).to_str().unwrap()).unwrap();
            sda_ios_string_free(feed);
            assert_eq!(result["ok"],true);
            assert_eq!(host.source_apple_loudness,Some(false));
            let mut second=[0.0_f32;2];
            assert_eq!(sda_ios_speakers_read(h,second.as_mut_ptr(),1),1);
            assert!((second[0]-0.25*crate::source_trim::GAIN).abs()<1e-7,"live Apple toggles must not remove the fixed source trim");
            sda_ios_speakers_close(h);
        }
    }
    #[test]
    fn speaker_target_is_fixed_before_read_and_cannot_retarget_after_read_started() {
        unsafe {
            let h = sda_ios_alac_speakers_create(false);
            let host = &mut *h.cast::<SpeakerHost>();
            host.pcm.extend(std::iter::repeat_n(0.02, 256 * 2));
            sda_ios_speakers_balance(h, true);
            sda_ios_speakers_apple_loudness(h, true);
            host.source_apple_loudness=Some(true);
            let m = CString::new(
                r#"{"integratedLufs":-10,"blocks":100,"truePeakDbtp":-2}"#,
            )
            .unwrap();
            let reply = sda_ios_speakers_measured(h, m.as_ptr());
            let response: Value =
                serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
            sda_ios_string_free(reply);
            assert_eq!(response["ok"], true);
            let expected = 0.02 * 10_f32.powf(-4.0 / 20.0);
            assert!((host.target_gain - 10_f32.powf(-4.0 / 20.0)).abs() < 1e-7);
            let mut out = [0.0; 256 * 2];
            assert_eq!(sda_ios_speakers_read(h, out.as_mut_ptr(), 256), 256);
            assert!((out[0] - expected).abs() < 1e-7);
            let fixed = host.target_gain;

            let late = CString::new(
                r#"{"integratedLufs":-30,"blocks":100,"truePeakDbtp":-2}"#,
            )
            .unwrap();
            let reply = sda_ios_speakers_measured(h, late.as_ptr());
            sda_ios_string_free(reply);
            sda_ios_speakers_apple_loudness(h, false);
            assert_eq!(host.target_gain, fixed, "late metadata or a toggle retargeted audible PCM");
            sda_ios_speakers_close(h);
        }
    }
    #[test]
    fn speaker_apple_toggle_recomputes_an_explicit_reference_before_read() {
        unsafe {
            let h = sda_ios_alac_speakers_create(false);
            sda_ios_speakers_balance(h, true);
            let host = &mut *h.cast::<SpeakerHost>();
            let tone: Vec<f32> = (0..7 * 48000)
                .map(|i| 0.25 * (i as f32 * std::f32::consts::TAU * 1000.0 / 48000.0).sin())
                .collect();
            let mut meter=crate::balance::LoudnessMeter::new(48000);
            meter.push(&[tone.clone(), tone]);
            let measured = meter.integrated();
            assert!(measured.blocks >= crate::balance::MIN_BLOCKS);
            host.target_gain = speaker_target_gain(false, &measured);
            host.fixed_measurement = Some(measured);
            let normal = host.target_gain;

            sda_ios_speakers_apple_loudness(h, true);
            let apple = host.target_gain;
            assert!(apple > normal * crate::source_trim::GAIN,
                "Apple's target plus trim bypass must exceed the normal fixed-trim path");
            sda_ios_speakers_close(h);
        }
    }
    #[test]
    fn system_speaker_decoder_applies_the_source_tag_before_its_first_pcm() {
        let fixture = include_bytes!("../../../packages/core/mpegh/fixtures/motion.mhas");
        let mut tagged = crate::mp4_extract::programme_loudness_packet(-10.0).unwrap();
        tagged.extend_from_slice(fixture);
        unsafe {
            let h = sda_ios_speakers_create(std::ptr::null_mut());
            assert!(!h.is_null());
            sda_ios_speakers_apple_loudness(h, true);
            sda_ios_speakers_balance(h, true);
            for chunk in tagged.chunks(60_000) {
                let reply = sda_ios_speakers_feed(h, chunk.as_ptr(), chunk.len(), false);
                let response: Value =
                    serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
                sda_ios_string_free(reply);
                assert_eq!(response["ok"], true, "{response}");
            }
            let host = &*h.cast::<SpeakerHost>();
            let decoder = host.decoder.as_ref().unwrap();
            assert_eq!(decoder.programme_loudness_lufs(), Some(-10.0));
            assert!((decoder.source_gain_db() + 4.0).abs() < 0.01);
            assert!((host.target_gain - 1.0).abs() < 1e-7);

            // The decoder has now produced PCM, so a later UI toggle cannot
            // retarget this track.
            sda_ios_speakers_apple_loudness(h, false);
            assert!((host.decoder.as_ref().unwrap().source_gain_db() + 4.0).abs() < 0.01);
            sda_ios_speakers_close(h);
        }
    }
    #[test]
    fn mp4_loudness_metadata_reaches_native_and_speaker_hosts_before_first_pcm() {
        let norm=b" 00000C44 00000C44 0000A34B 0000A34B 00000000 00000000 00000000 00000000 00000000 00000000";
        let(dir,path)=norm_mp4(norm);
        let path_string=path.to_str().unwrap();
        let cpath=CString::new(path_string).unwrap();
        unsafe {
            // Ordinary iOS native engine command.
            let host=Host {
                compressed_codec:None,last_tracking_pose:Mutex::new(None),
                orientation:Mutex::new(Default::default()),alac:Mutex::new(Default::default()),
                engine:Mutex::new(MobileEngine::new(EngineConfig::default(),None).unwrap()),
                output:Arc::new(PullOutput::default()),
            };
            let pointer=(&host as *const Host).cast_mut().cast();
            let operation=CString::new("programmeLoudness").unwrap();
            let args=CString::new(json!({"path":path_string,"codec":"alac"}).to_string()).unwrap();
            let reply=sda_ios_command(pointer,operation.as_ptr(),args.as_ptr());
            let response:Value=serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
            sda_ios_string_free(reply);
            assert_eq!(response["ok"],true,"{response}");
            assert_eq!(host.engine.lock().unwrap().balance.programme_loudness_lufs(),Some(-11.0));
            host.engine.lock().unwrap().compressed_input_bytes=1;
            let late=sda_ios_command(pointer,operation.as_ptr(),args.as_ptr());
            let response:Value=serde_json::from_str(CStr::from_ptr(late).to_str().unwrap()).unwrap();
            sda_ios_string_free(late);
            assert_eq!(response["ok"],false);

            // ALAC system speaker host: the Apple target correction is the only
            // gain; fixed source headroom must not make a quiet song quieter.
            let alac=sda_ios_alac_speakers_create(false);
            sda_ios_speakers_apple_loudness(alac,true);
            sda_ios_speakers_balance(alac,true);
            let codec=CString::new("alac").unwrap();
            let reply=sda_ios_speakers_load_programme_loudness(alac,cpath.as_ptr(),codec.as_ptr());
            let response:Value=serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
            sda_ios_string_free(reply);
            assert_eq!(response["value"]["found"],true,"{response}");
            let speaker=&*alac.cast::<SpeakerHost>();
            let measurement=speaker.fixed_measurement.as_ref().unwrap();
            assert_eq!(measurement.integrated_lufs,Some(-11.0));
            assert_eq!(measurement.blocks,crate::balance::MIN_BLOCKS);
            assert_eq!(measurement.true_peak_dbtp,None);
            assert!((speaker.target_gain-10_f32.powf(-3.0/20.0)).abs()<1e-7);
            let mut pcm=Vec::new();for _ in 0..4 {pcm.extend_from_slice(&0.25_f32.to_le_bytes());pcm.extend_from_slice(&(-0.25_f32).to_le_bytes());}
            let fed=sda_ios_alac_speakers_feed(alac,pcm.as_ptr(),pcm.len(),false);
            let response:Value=serde_json::from_str(CStr::from_ptr(fed).to_str().unwrap()).unwrap();
            sda_ios_string_free(fed);
            assert_eq!(response["value"]["queuedFrames"],4);
            let mut out=[0.0_f32;8];
            assert_eq!(sda_ios_speakers_read(alac,out.as_mut_ptr(),4),4);
            let expected=0.25_f32*10_f32.powf(-3.0/20.0);
            assert!((out[0]-expected).abs()<1e-6);
            let late=sda_ios_speakers_load_programme_loudness(alac,cpath.as_ptr(),codec.as_ptr());
            let response:Value=serde_json::from_str(CStr::from_ptr(late).to_str().unwrap()).unwrap();
            sda_ios_string_free(late);
            assert_eq!(response["ok"],false,"metadata after PCM must not retarget");
            sda_ios_speakers_close(alac);

            // MPEG-H speaker decoder owns both fixed headroom and metadata target.
            let mpegh=sda_ios_speakers_create(std::ptr::null_mut());
            sda_ios_speakers_apple_loudness(mpegh,true);
            sda_ios_speakers_balance(mpegh,true);
            let codec=CString::new("mpegh").unwrap();
            let reply=sda_ios_speakers_load_programme_loudness(mpegh,cpath.as_ptr(),codec.as_ptr());
            let response:Value=serde_json::from_str(CStr::from_ptr(reply).to_str().unwrap()).unwrap();
            sda_ios_string_free(reply);
            assert_eq!(response["value"]["found"],true,"{response}");
            let speaker=&*mpegh.cast::<SpeakerHost>();
            let decoder=speaker.decoder.as_ref().unwrap();
            assert_eq!(decoder.programme_loudness_lufs(),Some(-11.0));
            assert!((decoder.source_gain_db()+3.0).abs()<1e-5);
            sda_ios_speakers_close(mpegh);
        }
        let _=std::fs::remove_file(path);let _=std::fs::remove_dir(dir);
    }
}
struct SpeakerHost {
    decoder: Option<mpegh::MpeghDecoder>,
    av3a_decoder: Option<sda_core::StreamingDecoder>,
    alac: crate::alac_pcm::AlacPcm,
    channels: usize,
    upmix: bool,
    pcm: std::collections::VecDeque<f32>,
    events: std::collections::VecDeque<sda_core::ObjectEvent>,
    active: crate::ObjectSnapshot,
    meter: crate::balance::LoudnessMeter,
    balance_enabled: bool,
    apple_loudness: bool,
    source_apple_loudness: Option<bool>,
    target_gain: f32,
    gain: f32,
    read_started: bool,
    measure_only: bool,
    fixed_measurement: Option<crate::balance::Measurement>,
}
fn speaker_target_gain(apple_loudness: bool, measurement: &crate::balance::Measurement) -> f32 {
    let target = f64::from(if apple_loudness {
        crate::balance::APPLE_TARGET_LUFS
    } else {
        crate::balance::PROGRAMME_TARGET_LUFS
    });
    let source_trim_db = if apple_loudness { 0.0 } else { crate::source_trim::GAIN_DB };
    let db = crate::balance::master_gain_for_target(
        measurement.integrated_lufs.unwrap_or(f64::NAN) + source_trim_db,
        measurement.true_peak_dbtp.map(|peak| peak + source_trim_db),
        target,
    );
    10_f64.powf(db / 20.0) as f32
}
fn update_speaker_target(host: &mut SpeakerHost, measurement: &crate::balance::Measurement) {
    if !host.read_started {
        let apple_mode = host.source_apple_loudness.unwrap_or(host.apple_loudness && host.balance_enabled);
        host.target_gain = measurement
            .integrated_lufs
            .map_or(1.0, |_| speaker_target_gain(apple_mode, measurement));
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_create(error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(|| mpegh::MpeghDecoder::new_7_1_4()).unwrap_or_else(|_| Err("speaker decoder panic".into()));
    match result {
        Ok(mut decoder) => {
            decoder.use_playback_source_trim();
            Box::into_raw(Box::new(SpeakerHost { decoder: Some(decoder), av3a_decoder: None, alac: Default::default(), channels: 12, upmix: false, pcm: Default::default(), events: Default::default(), active: Default::default(),
            meter: crate::balance::LoudnessMeter::speakers_7_1_4(), balance_enabled: false, apple_loudness: false,
            source_apple_loudness:None, target_gain: 1.0, gain: 1.0, read_started: false, measure_only: false, fixed_measurement: None })).cast()
        },
        Err(e) => { if !error.is_null() { unsafe { *error = reply(Err(e)); } } std::ptr::null_mut() }
    }
}
// The shared AV3A decoder already emits 48 kHz labelled 7.1.4 PCM. No
// HRTF, room, downmix or process-global MPEG-H decoder enters this route.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_av3a_speakers_create(error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(|| sda_core::StreamingDecoder::new_for_playback("av3a"))
        .unwrap_or_else(|_| Err("Audio Vivid speaker decoder panic".into()));
    match result {
        Ok(decoder) => Box::into_raw(Box::new(SpeakerHost { decoder: None, av3a_decoder: Some(decoder),
            alac: Default::default(), channels: 12, upmix: false, pcm: Default::default(),
            events: Default::default(), active: Default::default(),
            meter: crate::balance::LoudnessMeter::speakers_7_1_4(), balance_enabled: false, apple_loudness: false,
            source_apple_loudness:None,
            target_gain: 1.0, gain: 1.0, read_started: false,
            measure_only: false, fixed_measurement: None })).cast(),
        Err(e) => { if !error.is_null() { unsafe { *error = reply(Err(e)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_feed(p: *mut std::ffi::c_void, bytes: *const u8, len: usize, finish: bool) -> *mut c_char {
    guarded(|| {
        if p.is_null() || (len > 0 && bytes.is_null()) || len > 65536 { return Err("invalid speaker input".into()); }
        let host = unsafe { &mut *p.cast::<SpeakerHost>() };
        let data = if len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(bytes, len) } };
        if let Some(decoder) = &mut host.decoder {
            if finish { decoder.flush()?; } else { decoder.push(data)?; }
        } else if let Some(decoder) = &mut host.av3a_decoder {
            if finish { decoder.flush(); } else { decoder.push(data)?; }
            let errors = decoder.drain_errors();
            if !errors.is_empty() { return Err(errors.join("; ")); }
        } else { return Err("not a compressed speaker source".into()); }
        loop {
            let next = if let Some(decoder) = &mut host.decoder { decoder.next_frame() }
                else { host.av3a_decoder.as_mut().and_then(|decoder| decoder.next_frame()) };
            let Some(mut frame) = next else { break; };
            if host.av3a_decoder.is_some() && !crate::balance::av3a_bed(&frame) {
                return Err("Audio Vivid system output requires the verified 7.1.4 speaker order; object scenes use the shared native renderer".into());
            }
            if frame.sample_rate != 48000 || frame.channels.len() != 12
                || frame.channels[0].is_empty() || frame.channels.iter().any(|ch| ch.len() != frame.channels[0].len()) {
                return Err("invalid system 7.1.4 speaker frame".into());
            }
            let frames = frame.channels[0].len();
            if host.events.len() + frame.events.len() > 262144 { return Err("speaker object timeline backlog exceeded".into()); }
            let events = std::mem::take(&mut frame.events);
            if host.measure_only {
                host.meter.push(&frame.channels);
                continue;
            }
            let apple_mode = *host.source_apple_loudness.get_or_insert(host.apple_loudness && host.balance_enabled);
            host.events.extend(events);
            host.events.make_contiguous().sort_by_key(|e| e.sample_pos);
            if host.av3a_decoder.is_some() { crate::source_trim::apply_with_apple_mode(&mut frame,apple_mode); }
            if host.pcm.len() + frames*12 > 8*48000*12 { return Err("speaker PCM backlog exceeded".into()); }
            for i in 0..frames { for channel in &frame.channels { host.pcm.push_back(channel[i]); } }
        }
        Ok(json!({"queuedFrames":host.pcm.len()/12,"channels":12,"sampleRate":48000,
            "balanceMeasurementReady":host.fixed_measurement.is_some() || host.decoder.as_ref().is_some_and(|decoder| decoder.programme_loudness_lufs().is_some())}))
    })
}
// PCM-only speaker host: never acquires the process-global MPEG-H decoder.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_alac_speakers_create(upmix: bool) -> *mut std::ffi::c_void {
    Box::into_raw(Box::new(SpeakerHost { decoder:None, av3a_decoder:None, alac:Default::default(), channels:if upmix {12} else {2}, upmix,
        pcm:Default::default(), events:Default::default(), active:Default::default(), meter:crate::balance::LoudnessMeter::new(48000),
        balance_enabled:false, apple_loudness:false, source_apple_loudness:None,
        target_gain:1.0, gain:1.0, read_started:false, measure_only:false, fixed_measurement:None })).cast()
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_alac_speakers_feed(p: *mut std::ffi::c_void, bytes: *const u8, len: usize, finish: bool) -> *mut c_char {
    guarded(|| {
        let host = unsafe { p.cast::<SpeakerHost>().as_mut() }.ok_or("speaker host unavailable")?;
        if host.decoder.is_some() || host.av3a_decoder.is_some() || (finish && len != 0) { return Err("invalid ALAC source".into()); }
        if !finish {
            let mut pcm = unsafe { alac_samples(bytes,len)? };
            if !host.measure_only && host.pcm.len() + pcm.len() > 8*48000*2 { return Err("speaker PCM backlog exceeded".into()); }
            if host.measure_only {
                let reference = vec![pcm.iter().step_by(2).copied().collect(),pcm.iter().skip(1).step_by(2).copied().collect()];
                host.meter.push(&reference);
            } else {
                if !pcm.is_empty() {
                    let apple_mode=*host.source_apple_loudness.get_or_insert(host.apple_loudness && host.balance_enabled);
                    if !apple_mode { crate::source_trim::samples(&mut pcm); }
                }
                // Fix the source mode on its first sample; later setting changes
                // cannot reinterpret already queued PCM.
                host.pcm.extend(pcm);
            }
        }
        Ok(json!({"queuedFrames":host.pcm.len()/2,"channels":host.channels,"sampleRate":48000,
            "balanceMeasurementReady":host.fixed_measurement.is_some()}))
    })
}
// Analysis uses a separate decoder and keeps no PCM/object backlog. Never audible.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_measure_only(p: *mut std::ffi::c_void) {
    if !p.is_null() { unsafe { (*p.cast::<SpeakerHost>()).measure_only = true; } }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_measurement(p: *mut std::ffi::c_void) -> *mut c_char {
    guarded(|| {
        if p.is_null() { return Err("invalid speaker handle".into()); }
        let host = unsafe { &*p.cast::<SpeakerHost>() };
        serde_json::to_value(host.fixed_measurement.clone().unwrap_or_else(|| host.meter.integrated())).map_err(|e| e.to_string())
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_measured(p: *mut std::ffi::c_void, measurement: *const c_char) -> *mut c_char {
    guarded(|| {
        if p.is_null() || measurement.is_null() { return Err("invalid speaker measurement".into()); }
        let host = unsafe { &mut *p.cast::<SpeakerHost>() };
        if host.read_started { return Err("speaker reference must precede playback PCM".into()); }
        let m: crate::balance::Measurement = serde_json::from_str(unsafe { CStr::from_ptr(measurement) }.to_str().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if m.integrated_lufs.is_some_and(|v| !v.is_finite()) || m.true_peak_dbtp.is_some_and(|v| !v.is_finite()) {
            return Err("nonfinite speaker measurement".into());
        }
        update_speaker_target(host, &m);
        host.fixed_measurement = Some(m);
        Ok(json!(true))
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_read(p: *mut std::ffi::c_void, out: *mut f32, capacity_frames: usize) -> usize {
    if p.is_null() || out.is_null() || capacity_frames > 4096 { return 0; }
    let host = unsafe { &mut *p.cast::<SpeakerHost>() };
    let alac = host.decoder.is_none() && host.av3a_decoder.is_none();
    let frames = capacity_frames.min(host.pcm.len()/if alac { 2 } else { host.channels });
    if frames == 0 { return 0; }
    let converted = if alac {
        host.channels = host.alac.live_channels(host.upmix);
        let pcm: Vec<f32> = host.pcm.drain(..frames*2).collect();
        match host.alac.live_frame(&pcm,host.upmix,0) {
            Ok(frame) => Some(frame), Err(_) => return 0,
        }
    } else { None };
    // A tagged MPEG-H stream already applied its correction inside the decoder.
    let decoder_has_reference = host.decoder.as_ref().is_some_and(|decoder| decoder.programme_loudness_lufs().is_some());
    let selected_gain = if host.balance_enabled && !decoder_has_reference { host.target_gain } else { 1.0 };
    if frames > 0 && !host.read_started {
        host.gain = selected_gain;
        host.read_started = true;
    }
    for i in 0..frames {
        let target = selected_gain;
        // A single smooth gain for all 12 channels, including LFE. No remapping.
        host.gain += (target - host.gain).clamp(-1.0/12000.0, 1.0/12000.0);
        for ch in 0..host.channels {
            let sample = if let Some(frame) = &converted {
                frame.channels[[0,1,2,3,6,7,4,5,8,9,10,11][ch]][i]
            } else { host.pcm.pop_front().unwrap_or(0.0) };
            unsafe { *out.add(i*host.channels+ch) = sample * host.gain; }
        }
    }
    frames
}
// Control-thread only. Callers provide space for 12 channels when live mode is used.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_alac_speakers_upmix(p: *mut std::ffi::c_void, enabled: bool) {
    if let Some(host) = unsafe { p.cast::<SpeakerHost>().as_mut() } {
        if host.decoder.is_none() && host.av3a_decoder.is_none() { host.upmix = enabled; }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_channels(p: *mut std::ffi::c_void) -> usize {
    unsafe { p.cast::<SpeakerHost>().as_ref() }.map_or(0, |h| h.channels)
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_objects(p: *mut std::ffi::c_void, clock: u64) -> *mut c_char {
    guarded(|| {
        if p.is_null() { return Err("invalid speaker handle".into()); }
        let host = unsafe { &mut *p.cast::<SpeakerHost>() };
        serde_json::to_value(crate::snapshot_at_clock(&mut host.events, &mut host.active, clock)).map_err(|e| e.to_string())
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_apple_loudness(p: *mut std::ffi::c_void, enabled: bool) {
    if let Some(host) = unsafe { p.cast::<SpeakerHost>().as_mut() } {
        host.apple_loudness = enabled;
        if let Some(decoder) = &mut host.decoder {
            decoder.set_apple_loudness(enabled);
        }
        if let Some(measurement) = host.fixed_measurement.clone() {
            update_speaker_target(host, &measurement);
        }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_balance(p: *mut std::ffi::c_void, enabled: bool) {
    if let Some(host) = unsafe { p.cast::<SpeakerHost>().as_mut() } {
        host.balance_enabled = enabled;
        if let Some(decoder) = &mut host.decoder {
            decoder.set_playback_balance(enabled);
        }
        if let Some(measurement) = host.fixed_measurement.clone() {
            update_speaker_target(host, &measurement);
        }
    }
}
/// Read bounded MP4 programme metadata for the speaker host before its first
/// compressed/PCM input. ALAC and Audio Vivid keep the fixed -12 dB source trim
/// in the host and receive only the metadata target correction; MPEG-H applies
/// both inside its decoder.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_load_programme_loudness(
    p: *mut std::ffi::c_void, path: *const c_char, codec: *const c_char,
) -> *mut c_char {
    guarded(|| {
        if p.is_null() || path.is_null() || codec.is_null() { return Err("invalid speaker loudness input".into()); }
        let host = unsafe { &mut *p.cast::<SpeakerHost>() };
        if host.measure_only { return Err("programme metadata cannot configure a measurement-only host".into()); }
        if host.read_started || !host.pcm.is_empty() {
            return Err("programme loudness metadata must precede playback PCM".into());
        }
        let codec=unsafe{text(codec)?};
        let expected=if host.decoder.is_some(){"mpegh"}else if host.av3a_decoder.is_some(){"av3a"}else{"alac"};
        if codec!=expected { return Err(format!("programme loudness codec {codec} does not match speaker source {expected}")); }
        let path=unsafe{text(path)?};
        let lufs=crate::mp4_extract::programme_loudness(std::path::Path::new(path),codec);
        if let Some(lufs)=lufs {
            let measurement=crate::balance::Measurement {
                integrated_lufs:Some(lufs),blocks:crate::balance::MIN_BLOCKS,true_peak_dbtp:None,
            };
            if let Some(decoder)=&mut host.decoder {
                decoder.set_programme_loudness_metadata(Some(lufs))?;
            } else if host.fixed_measurement.is_none() {
                update_speaker_target(host,&measurement);
                host.fixed_measurement=Some(measurement);
            }
        }
        Ok(json!({"found":lufs.is_some()}))
    })
}
/// Install one source-file loudness scalar before any PCM enters the speaker host.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_set_programme_loudness(
    p: *mut std::ffi::c_void, lufs: f64,
) -> *mut c_char {
    guarded(|| {
        if p.is_null() { return Err("invalid speaker handle".into()); }
        let host=unsafe { &mut *p.cast::<SpeakerHost>() };
        if host.measure_only { return Err("programme metadata cannot configure a measurement-only host".into()); }
        if !lufs.is_finite() || !(-57.75..=6.0).contains(&lufs) {
            return Err("invalid programme loudness metadata".into());
        }
        if host.read_started || !host.pcm.is_empty() {
            return Err("programme loudness metadata must precede playback PCM".into());
        }
        if let Some(decoder)=&mut host.decoder {
            decoder.set_programme_loudness_metadata(Some(lufs))?;
        } else {
            let measurement=crate::balance::Measurement {
                integrated_lufs:Some(lufs),blocks:crate::balance::MIN_BLOCKS,true_peak_dbtp:None,
            };
            update_speaker_target(host,&measurement);
            host.fixed_measurement=Some(measurement);
        }
        Ok(json!({"found":true}))
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_speakers_close(p: *mut std::ffi::c_void) {
    if !p.is_null() { drop(unsafe { Box::from_raw(p.cast::<SpeakerHost>()) }); }
}


// Experimental source-frame ABI, control thread only. No HRTF or speaker rendering.
// Caller serializes all calls and owns exactly one decoder; JSON is never used on RT.
struct SourceHost {
    decoder: mpegh::MpeghDecoder,
    frames: std::collections::VecDeque<sda_core::FrameData>,
    queued: usize,
    finished: bool,
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_sources_create(error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(mpegh::MpeghDecoder::new)
        .unwrap_or_else(|_| Err("source decoder panic".into()));
    match result {
        Ok(decoder) => Box::into_raw(Box::new(SourceHost { decoder, frames: Default::default(), queued: 0, finished: false })).cast(),
        Err(e) => { if !error.is_null() { unsafe { *error = reply(Err(e)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_sources_feed(p: *mut std::ffi::c_void, bytes: *const u8, len: usize, finish: bool) -> *mut c_char {
    guarded(|| {
        if p.is_null() || (len > 0 && bytes.is_null()) || len > 65536 || (finish && len != 0) {
            return Err("invalid source input".into());
        }
        let host = unsafe { &mut *p.cast::<SourceHost>() };
        if host.finished { return Err("source decoder already finished".into()); }
        if finish { host.decoder.flush()?; host.finished = true; }
        else { host.decoder.push(if len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(bytes, len) } })?; }
        while let Some(frame) = host.decoder.next_frame() {
            if frame.sample_rate != 48000 || frame.channels.is_empty() || frame.channels.len() > sda_core::MAX_DECODED_SOURCE_CHANNELS {
                return Err("invalid source format".into());
            }
            let n = frame.channels[0].len();
            if n == 0 || n > 4096 || frame.channels.iter().any(|c| c.len() != n || c.iter().any(|v| !v.is_finite())) {
                return Err("invalid source PCM".into());
            }
            if host.queued + n > 8*48000 { return Err("source PCM backlog exceeded".into()); }
            host.queued += n;
            host.frames.push_back(frame);
        }
        Ok(json!({"queuedFrames":host.queued,"finished":host.finished}))
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_sources_next(p: *mut std::ffi::c_void) -> *mut c_char {
    guarded(|| {
        let host = unsafe { p.cast::<SourceHost>().as_mut() }.ok_or("source decoder unavailable")?;
        let Some(frame) = host.frames.pop_front() else { return Ok(Value::Null); };
        host.queued -= frame.channels[0].len();
        Ok(json!({"sampleRate":frame.sample_rate,"samplePos":frame.sample_pos,
            "channels":frame.channels,"labels":frame.labels,"bedLabels":frame.raw_bed_labels,
            "objects":frame.object_channels,"events":frame.events}))
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_sources_close(p: *mut std::ffi::c_void) {
    if !p.is_null() { drop(unsafe { Box::from_raw(p.cast::<SourceHost>()) }); }
}

// Asset IO and FFT preparation intentionally require no playback handle/lock.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_prepare_cues(
    path: *const c_char,
    layout: *const c_char,
    gain: f32,
    diffuse_field_tuning: bool,
    per_source_diffuse_field: bool,
    error: *mut *mut c_char,
) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_with_diffuse_field_mode(
            unsafe { text(path)? },
            unsafe { text(layout)? },
            gain,
            diffuse_field_tuning,
            per_source_diffuse_field,
        )
    })).unwrap_or_else(|_| Err("cue preparation panic".into()));
    match result {
        Ok(update) => Box::into_raw(Box::new(Some(update))).cast(),
        Err(e) => { if !error.is_null() { unsafe { *error = reply(Err(e)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_prepare_reference(
    path: *const c_char,
    layout: *const c_char,
    id: *const c_char,
    gain: f32,
    diffuse_field_tuning: bool,
    per_source_diffuse_field: bool,
    error: *mut *mut c_char,
) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_reference_with_diffuse_field_mode(
            unsafe { text(path)? },
            unsafe { text(layout)? },
            unsafe { text(id)? },
            gain,
            diffuse_field_tuning,
            per_source_diffuse_field,
        )
    })).unwrap_or_else(|_| Err("reference-room preparation panic".into()));
    match result {
        Ok(update) => Box::into_raw(Box::new(Some(update))).cast(),
        Err(e) => { if !error.is_null() { unsafe { *error = reply(Err(e)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_apply_cues(p: *mut std::ffi::c_void, prepared: *mut std::ffi::c_void) -> *mut c_char {
    guarded(|| {
        if p.is_null() || prepared.is_null() { return Err("null cue handle".into()); }
        let host = unsafe { &*(p as *mut Host) };
        let update = unsafe { &mut *(prepared as *mut Option<sda_native_renderer::live_spatial_cues::PreparedCueUpdate>) };
        host.engine.lock().map_err(|_| "engine lock poisoned")?.apply_spatial_cue_update(update.take().ok_or("cue update already consumed")?)?;
        Ok(Value::Null)
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_free_cues(p: *mut std::ffi::c_void) {
    if !p.is_null() { drop(unsafe { Box::from_raw(p as *mut Option<sda_native_renderer::live_spatial_cues::PreparedCueUpdate>) }); }
}

#[cfg(test)]
mod alac_tests {
    use super::*;
    unsafe fn value(p: *mut c_char) -> Value {
        let result: Value = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
        unsafe { sda_ios_string_free(p) };
        assert_eq!(result["ok"],true,"{result}"); result["value"].clone()
    }
    struct Close(*mut std::ffi::c_void);
    impl Drop for Close { fn drop(&mut self) { unsafe { sda_ios_speakers_close(self.0) }; } }
    #[test]
    fn stereo_and_upmix_speaker_pcm_have_correct_order_and_no_fake_objects() {
        for upmix in [false,true] {
            let h = unsafe { sda_ios_alac_speakers_create(upmix) }; let _close = Close(h);
            let pcm: [f32;4] = [0.6,0.2,-0.2,0.4];
            let trimmed=pcm.map(|v|v*crate::source_trim::GAIN);
            let status = unsafe { value(sda_ios_alac_speakers_feed(h,pcm.as_ptr().cast(),16,false)) };
            let channels = if upmix {12} else {2};
            assert_eq!(status["queuedFrames"],2); assert_eq!(status["channels"],channels);
            let mut result=vec![99.0;2*channels+1];
            assert_eq!(unsafe { sda_ios_speakers_read(h,result.as_mut_ptr(),2) },2);
            assert_eq!(result[2*channels],99.0); // no writes beyond actual channel count
            if upmix {
                let expected=crate::alac_pcm::AlacPcm::default().frame(&trimmed,true,0).unwrap();
                for (ch,source) in [0,1,2,3,6,7,4,5,8,9,10,11].into_iter().enumerate() {
                    assert_eq!(result[ch],expected.channels[source][0]);
                    assert_eq!(result[12+ch],expected.channels[source][1]);
                }
            } else { assert_eq!(&result[..4],&trimmed); }
            assert_eq!(unsafe { value(sda_ios_speakers_objects(h,2)) },json!({}));
            assert_eq!(unsafe { value(sda_ios_alac_speakers_feed(h,std::ptr::null(),0,true)) }["queuedFrames"],0);
        }
    }
    #[test]
    fn vivid_system_output_trims_first_pcm_once_with_balance_on_or_off() {
        let bytes=include_bytes!("../../../packages/core/tests/fixtures/av3a-7-1-4-three-frames.av3a");
        let mut raw=sda_core::StreamingDecoder::new("av3a").unwrap();raw.push(bytes).unwrap();
        let expected=raw.next_frame().unwrap();
        for balance in [false,true] {
            let mut error=std::ptr::null_mut();let h=unsafe{sda_ios_av3a_speakers_create(&mut error)};assert!(!h.is_null());let _close=Close(h);
            unsafe{sda_ios_speakers_balance(h,balance);value(sda_ios_speakers_feed(h,bytes.as_ptr(),bytes.len(),false));}
            let mut output=vec![0.;512*12];assert_eq!(unsafe{sda_ios_speakers_read(h,output.as_mut_ptr(),512)},512);
            for i in 0..512 {for channel in 0..12 {assert_eq!(output[i*12+channel],expected.channels[channel][i]*crate::source_trim::GAIN);}}
        }
    }
    #[test]
    fn alac_speaker_live_switch_preserves_queued_stereo_and_balance() {
        let h = unsafe { sda_ios_alac_speakers_create(false) }; let _close=Close(h);
        let pcm: Vec<f32> = (0..20000).flat_map(|i| [0.1+i as f32*0.000001,-0.2]).collect();
        unsafe { value(sda_ios_alac_speakers_feed(h,pcm.as_ptr().cast(),pcm.len()*4,false)); }
        let cached=CString::new(r#"{"integratedLufs":0,"truePeakDbtp":-3,"blocks":100}"#).unwrap();
        unsafe { value(sda_ios_speakers_measured(h,cached.as_ptr())); sda_ios_speakers_balance(h,true); }
        let gain=10f32.powf(-6.0/20.0)*crate::source_trim::GAIN;
        let mut consumed=0;
        for enabled in [false,true,false,true,false] {
            unsafe { sda_ios_alac_speakers_upmix(h,enabled); }
            for _ in 0..4 {
                let mut out=vec![99.0;1000*12+1];
                assert_eq!(unsafe { sda_ios_speakers_read(h,out.as_mut_ptr(),1000) },1000);
                let channels=unsafe { sda_ios_speakers_channels(h) };
                assert!(channels==2 || channels==12);
                assert_eq!(out[1000*channels],99.0);
                if channels==2 {
                    for i in 0..1000 {
                        assert!((out[2*i]-pcm[2*(consumed+i)]*gain).abs()<1e-6);
                        assert!((out[2*i+1]-pcm[2*(consumed+i)+1]*gain).abs()<1e-6);
                    }
                }
                consumed+=1000;
            }
            let host=unsafe { &*h.cast::<SpeakerHost>() };
            assert_eq!(host.pcm.len(),(20000-consumed)*2);
            assert!(host.balance_enabled && host.fixed_measurement.is_some());
            assert_eq!(host.alac.live_channels(enabled),if enabled {12} else {2});
        }
        assert_eq!(consumed,20000);
        assert_eq!(unsafe { value(sda_ios_alac_speakers_feed(h,std::ptr::null(),0,true)) }["queuedFrames"],0);
    }
    #[test]
    fn balance_is_one_linked_gain_and_analysis_keeps_no_pcm() {
        let pcm: Vec<f32> = (0..8192).map(|i| 0.5*(i as f32*0.03).sin()).collect();
        let a=unsafe { sda_ios_alac_speakers_create(false) }; let _a=Close(a);
        let b=unsafe { sda_ios_alac_speakers_create(true) }; let _b=Close(b);
        for h in [a,b] { unsafe { sda_ios_speakers_measure_only(h); } }
        for _ in 0..80 { for h in [a,b] { unsafe { value(sda_ios_alac_speakers_feed(h,pcm.as_ptr().cast(),pcm.len()*4,false)); } } }
        let measured=unsafe { value(sda_ios_speakers_measurement(a)) };
        assert_eq!(measured,unsafe { value(sda_ios_speakers_measurement(b)) });
        assert!(measured["integratedLufs"].is_number());
        let mut out=[0.0;12];
        assert_eq!(unsafe { sda_ios_speakers_read(b,out.as_mut_ptr(),1) },0);
        let h=unsafe { sda_ios_alac_speakers_create(true) }; let _close=Close(h);
        let cached=CString::new(json!({"integratedLufs":0.0,"truePeakDbtp":-3.0,"blocks":100}).to_string()).unwrap();
        unsafe { value(sda_ios_speakers_measured(h,cached.as_ptr())); sda_ios_speakers_balance(h,true); }
        unsafe { value(sda_ios_alac_speakers_feed(h,pcm.as_ptr().cast(),pcm.len()*4,false)); }
        assert_eq!(unsafe { sda_ios_speakers_read(h,out.as_mut_ptr(),1) },1);
        let expected=crate::alac_pcm::AlacPcm::default().frame(&pcm,true,0).unwrap();
        for (ch,source) in [0,1,2,3,6,7,4,5,8,9,10,11].into_iter().enumerate() {
            assert!((out[ch]-expected.channels[source][0]*crate::source_trim::GAIN*10f32.powf(-6.0/20.0)).abs()<1e-6);
        }
    }
    #[test]
    fn alac_upmix_uncached_meter_uses_original_stereo_and_starts_at_unity() {
        let mut stereo = crate::balance::VolumeBalance::default(); stereo.enabled = true;
        let mut upmixed = crate::balance::VolumeBalance::default(); upmixed.enabled = true;
        let mut adapter = crate::alac_pcm::AlacPcm::default();
        let mut latest: (Option<crate::balance::Measurement>, Option<crate::balance::Measurement>) = (None, None);
        for start in (0..48000*8).step_by(4096) {
            let pcm: Vec<f32> = (start..start+4096).flat_map(|i| {
                [0.5*(i as f32*0.13).sin(),0.25*(i as f32*0.17).sin()]
            }).collect();
            let dry=adapter.frame(&pcm,false,start as u64).unwrap();
            let reference=dry.channels.clone();
            let wet=adapter.frame(&pcm,true,start as u64).unwrap();
            let a=stereo.measure(dry,None); let b=upmixed.measure(wet,Some(reference));
            if let Some(m) = a.measurement.clone() { latest.0 = Some(m); }
            if let Some(m) = b.measurement.clone() { latest.1 = Some(m); }
            stereo.route(&a); upmixed.route(&b);
            assert_eq!(stereo.gain_db,upmixed.gain_db);
            assert_eq!(stereo.gain_db,0.0,"cold ALAC must not acquire a late programme cut");
            assert!(stereo.eligible && upmixed.eligible);
        }
        assert_eq!(serde_json::to_value(&latest.0).unwrap(),serde_json::to_value(&latest.1).unwrap(),
            "upmix metering must describe the original stereo master");
        assert!(latest.0.unwrap().integrated_lufs.unwrap() > -18.0);
        stereo.finish(); upmixed.finish();
        assert_eq!(serde_json::to_value(stereo.complete_measurement()).unwrap(),
            serde_json::to_value(upmixed.complete_measurement()).unwrap());
    }
    // Exercise the real native FIFO, not only the eligibility/status flags.
    #[test]
    fn alac_native_balance_changes_output_pcm_in_stereo_and_upmix() {
        fn render(enabled: bool, upmix: bool, cached: bool, toggle: bool, live: bool) -> Vec<f32> {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let path = CString::new(root.join("apps/mobile/assets/hrtf-restored/hrtf-dense/hrtf-set.json").to_str().unwrap()).unwrap();
            let config = CString::new(json!({"sampleRate":48000,"outputChannels":2,"layout":if upmix {"7.1.4"} else {"2.0"},"directObjectHrtf":true,"directionalHrtf":true}).to_string()).unwrap();
            let mut error = std::ptr::null_mut();
            let h = unsafe { sda_ios_create(config.as_ptr(),path.as_ptr(),&mut error) };
            if h.is_null() { unsafe { value(error); } panic!("create failed"); }
            struct NativeClose(*mut std::ffi::c_void);
            impl Drop for NativeClose { fn drop(&mut self) { unsafe { sda_ios_close(self.0); } } }
            let _close = NativeClose(h);
            for (op,args) in [("balance",json!({"enabled":enabled})),
                ("measured",json!({"json":r#"{"integratedLufs":0,"blocks":100,"truePeakDbtp":-3}"#}))] {
                if op == "measured" && !cached { continue; }
                let op=CString::new(op).unwrap(); let args=CString::new(args.to_string()).unwrap();
                unsafe { value(sda_ios_command(h,op.as_ptr(),args.as_ptr())); }
            }
            let frames = 48000*4;
            let amplitude = if cached { 0.002 } else { 0.5 };
            for start in (0..frames).step_by(4096) {
                let pcm: Vec<f32> = (start..(start+4096).min(frames)).flat_map(|i| {
                    [amplitude*(i as f32*0.13).sin(),amplitude*0.5*(i as f32*0.17).sin()]
                }).collect();
                unsafe { value(sda_ios_alac_feed(h,pcm.as_ptr().cast(),pcm.len()*4,if live { start >= 48000 && start < 96000 } else { upmix })); }
            }
            unsafe { value(sda_ios_command(h,c"finish".as_ptr(),c"{}".as_ptr())); }
            let host = unsafe { &*h.cast::<Host>() };
            let deadline=Instant::now()+Duration::from_secs(30);
            let mut output=Vec::new();
            let mut toggles=0;
            while output.len()<frames*2 {
                let mut l=[0.0;512]; let mut r=[0.0;512];
                let n=pull(&host.output,&mut l,&mut r);
                for i in 0..n { output.extend_from_slice(&[l[i],r[i]]); }
                if toggle && toggles < 2 && output.len() >= (toggles+1)*96000 {
                    let args = CString::new(json!({"enabled":toggles == 1}).to_string()).unwrap();
                    unsafe { value(sda_ios_command(h,c"balance".as_ptr(),args.as_ptr())); }
                    toggles+=1;
                }
                assert!(Instant::now()<deadline,"native ALAC output stalled");
                if n==0 { std::thread::sleep(Duration::from_millis(1)); }
            }
            output.truncate(frames*2); output
        }
        for upmix in [false,true] {
            let bypass=render(false,upmix,true,false,false); let balanced=render(true,upmix,true,false,false);
            let gain=10f32.powf(-6.0/20.0);
            assert!(bypass.iter().any(|v|v.abs()>1e-5));
            for (a,b) in bypass.iter().zip(&balanced).skip(8192) {
                assert!((a*gain-b).abs()<2e-6,"expected linked -6 dB without extra stereo makeup: upmix={upmix}, bypass={a}, balanced={b}");
            }
        }
        // The fixed source trim is already active in both outputs. This short,
        // calibrated clip needs no additional automatic programme attenuation.
        let bypass=render(false,true,false,false,false);
        let balanced=render(true,true,false,false,false);
        let energy = |pcm: &[f32]| pcm.iter().map(|v| (*v as f64).powi(2)).sum::<f64>();
        let ratio=energy(&balanced[48000*4..])/energy(&bypass[48000*4..]);
        assert!(ratio.is_finite() && (ratio-1.).abs()<0.001,"cold ALAC must keep its fixed source trim: energy ratio={ratio}");
        // Toggle off at one second and on at two, without restarting/pausing.
        let switched=render(true,true,true,true,false);
        let stable=render(true,true,true,false,false);
        let energy_slice = |pcm: &[f32], from: usize, to: usize| energy(&pcm[from..to]) / (to-from) as f64;
        let baseline=energy_slice(&stable,48000,96000);
        let off=energy_slice(&switched,144000,180000);
        let on=energy_slice(&switched,288000,360000);
        assert!((off/baseline-10f64.powf(6.0/10.0)).abs()<0.05,"toggle off did not restore unity: {}",off/baseline);
        assert!((on/baseline-1.0).abs()<0.02,"toggle on did not restore balance: {}",on/baseline);
        // Same native handle and continuously increasing PCM timestamps, dry ->
        // wet -> dry. Settled regions must match the corresponding static path.
        let dry=render(false,false,true,false,false);
        let wet=render(false,true,true,false,false);
        let live=render(false,false,true,false,true);
        assert_eq!(live.len(),48000*4*2);
        for (range,reference) in [(64000..88000,&wet),(160000..185000,&dry)] {
            for i in range { for ch in 0..2 {
                assert!((live[i*2+ch]-reference[i*2+ch]).abs()<2e-5,
                    "live mode lost continuity at {i}:{ch}: {} vs {}",live[i*2+ch],reference[i*2+ch]);
            } }
        }

    }
    #[test]
    fn ku100_adapter_preserves_source_clock_and_balance_eligibility() {
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        let pcm=vec![0.2f32;8192];
        let frame=crate::alac_pcm::AlacPcm::default().frame(&pcm,true,0).unwrap();
        engine.feed_alac_pcm(frame).unwrap();
        assert_eq!(engine.decoded_sample_pos(),4096);
        let mut pending=engine.pending.lock().unwrap(); let frame=pending.pop_front().unwrap(); drop(pending);
        engine.balance.route(&frame);
        assert!(engine.balance.eligible);
        assert_eq!(frame.frame.raw_bed_labels,vec!["L","R"]);
    }
}

#[cfg(test)]
#[path = "av3a_system_tests.rs"]
mod av3a_system_tests;

#[cfg(test)]
#[path = "av3a_native_tests.rs"]
mod av3a_native_tests;
#[no_mangle]
pub unsafe extern "C" fn sda_ios_sdar_metadata(path:*const c_char)->*mut c_char {
 guarded(||{let path=unsafe{text(path)?};if !sda_format::BedFile::is_sda(path){return Ok(Value::Null);}sda_format::metadata::track_metadata(path)})
}

#[no_mangle]
pub unsafe extern "C" fn sda_ios_is_sdar(path:*const c_char)->i32{std::panic::catch_unwind(||{let Ok(path)=(unsafe{text(path)})else{return 0};i32::from(sda_format::BedFile::is_sda(path))}).unwrap_or(0)}

// The feeder owns the analysis handle; no callback/engine lock is needed.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_mpegh_reference_create(path:*const c_char,speakers:bool,error:*mut *mut c_char)->*mut std::ffi::c_void {
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||mpegh::NormalizationAnalysis::open(std::path::Path::new(unsafe{text(path)?}),speakers)))
        .unwrap_or_else(|_|Err("360RA reference initialization panic".into()));
    match result {Ok(analysis)=>Box::into_raw(Box::new(analysis)).cast(),Err(e)=>{if !error.is_null(){unsafe{*error=reply(Err(e));}}std::ptr::null_mut()}}
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_mpegh_reference_step(p:*mut std::ffi::c_void)->*mut c_char {
    guarded(||unsafe{p.cast::<mpegh::NormalizationAnalysis>().as_mut()}.ok_or("360RA reference unavailable")?.step())
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_mpegh_reference_close(p:*mut std::ffi::c_void) {
    if !p.is_null(){drop(unsafe{Box::from_raw(p.cast::<mpegh::NormalizationAnalysis>())});}
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_stereo_reference_create(path: *const c_char, alac: bool, error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::stereo_reference::FreshStereoReference::open(unsafe { text(path)? }, alac)
    })).unwrap_or_else(|_| Err("stereo reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)).cast(),
        Err(message) => { if !error.is_null() { unsafe { *error = reply(Err(message)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_av3a_reference_create(path: *const c_char, error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::av3a_reference::open(unsafe { text(path)? })
    })).unwrap_or_else(|_| Err("Audio Vivid reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)).cast(),
        Err(message) => { if !error.is_null() { unsafe { *error = reply(Err(message)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_av3a_reference_create_with_hrtf(path: *const c_char, hrtf: *const c_char, error: *mut *mut c_char) -> *mut std::ffi::c_void {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::av3a_reference::open_with_hrtf(unsafe { text(path)? },unsafe { text(hrtf)? })
    })).unwrap_or_else(|_| Err("Audio Vivid reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)).cast(),
        Err(message) => { if !error.is_null() { unsafe { *error = reply(Err(message)); } } std::ptr::null_mut() }
    }
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_stereo_reference_step(p: *mut std::ffi::c_void) -> *mut c_char {
    guarded(|| {
        let reference = unsafe { p.cast::<crate::stereo_reference::FreshStereoReference>().as_mut() }.ok_or("stereo reference unavailable")?;
        serde_json::to_value(reference.step(65536)?).map_err(|e| e.to_string())
    })
}
#[no_mangle]
pub unsafe extern "C" fn sda_ios_stereo_reference_close(p: *mut std::ffi::c_void) {
    if !p.is_null() { drop(unsafe { Box::from_raw(p.cast::<crate::stereo_reference::FreshStereoReference>()) }); }
}

#[cfg(test)]
mod fresh_reference_bridge_tests {
    use super::*;
    fn decode(p:*mut c_char)->Value {
        let result:Value=serde_json::from_str(unsafe {CStr::from_ptr(p)}.to_str().unwrap()).unwrap();
        unsafe {sda_ios_string_free(p)};assert_eq!(result["ok"],true,"{result}");result["value"].clone()
    }
    #[test]
    fn fresh_reference_bridge_accepts_complete_short_source_before_pcm() {
        let path=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/loudness/short-48000.m4a");
        let path=CString::new(path.to_str().unwrap()).unwrap();let mut error=std::ptr::null_mut();
        let reference=unsafe {sda_ios_stereo_reference_create(path.as_ptr(),true,&mut error)};
        if reference.is_null() {panic!("create failed: {}",decode(error));}
        let measured=loop {
            let step=decode(unsafe {sda_ios_stereo_reference_step(reference)});
            if step["done"]==true {break step["measurement"].clone();}
            assert!(step.get("measurement").is_none());
        };
        unsafe {sda_ios_stereo_reference_close(reference)};
        assert!(measured["blocks"].as_u64().unwrap()<crate::balance::MIN_BLOCKS as u64);
        let mut engine=MobileEngine::new(EngineConfig::default(),None).unwrap();
        engine.set_measured_loudness(&measured.to_string()).unwrap();
        assert_eq!(engine.balance.reference_policy(),crate::stereo_reference::POLICY);
        engine.balance.enabled=true;assert!(engine.balance.prime_av3a_startup(0,false).is_some());assert!(engine.balance.gain_db < -5.);
        let mut partial=measured;partial["complete"]=json!(false);
        let mut other=MobileEngine::new(EngineConfig::default(),None).unwrap();assert!(other.set_measured_loudness(&partial.to_string()).is_err());
    }
}
#[cfg(test)] mod seek_callback_tests {
 use super::*;
 unsafe fn value(p:*mut c_char)->Value{
  assert!(!p.is_null());let reply:Value=serde_json::from_str(unsafe{CStr::from_ptr(p)}.to_str().unwrap()).unwrap();unsafe{sda_ios_string_free(p)};
  assert_eq!(reply["ok"],true,"{reply}");reply["value"].clone()
 }
 unsafe fn command(h:*mut std::ffi::c_void,op:&str,args:Value)->Value{let op=CString::new(op).unwrap();let args=CString::new(args.to_string()).unwrap();unsafe{value(sda_ios_command(h,op.as_ptr(),args.as_ptr()))}}
 #[test] fn prepared_av3a_restarts_reach_actual_output_across_track_switches(){
  let (Ok(vivid),Ok(atmos),Ok(hrtf))=(std::env::var("SDA_AV3A_SEEK_FILE"),std::env::var("SDA_ATMOS_SEEK_FILE"),std::env::var("SDA_SEEK_HRTF"))else{return;};
  // Analyse once, then reuse only the scalar programme parameters, just as a
  // retained queue source does. No rendered PCM is kept between tracks.
  let mut reference=crate::av3a_reference::open(&vivid).unwrap();
  let measured=loop{let step=reference.step(65536).unwrap();if step.done{break serde_json::to_string(&step.measurement.unwrap()).unwrap();}};
  drop(reference);
  for (index,codec) in ["eac3","av3a","eac3","av3a"].iter().enumerate(){
   let config=CString::new(json!({"sampleRate":48000,"outputChannels":2,"layout":"7.1.4","sourceCodec":codec,"directObjectHrtf":true,"directionalHrtf":true,"objectRendering":true}).to_string()).unwrap();
   let path=CString::new(hrtf.clone()).unwrap();let mut error=std::ptr::null_mut();let h=unsafe{sda_ios_create(config.as_ptr(),path.as_ptr(),&mut error)};
   assert!(!h.is_null(),"create {codec} failed");
   struct Close(*mut std::ffi::c_void);impl Drop for Close{fn drop(&mut self){unsafe{sda_ios_close(self.0)}}}let _close=Close(h);
   unsafe{
    command(h,"openIndexed",json!({"path":if *codec=="av3a"{&vivid}else{&atmos},"codec":codec}));
    command(h,"balance",json!({"enabled":true}));
    if *codec=="av3a"{command(h,"measured",json!({"json":measured}));}
    command(h,"pause",json!({"paused":false}));
   }
   let start=Instant::now();let mut left=[0f32;512];let mut right=[0f32;512];let mut audible=false;
   while start.elapsed()<Duration::from_secs(5){
    let status=unsafe{command(h,"status",json!({}))};
    let decoded=status["decodedSamplePos"].as_u64().unwrap();let consumed=status["consumedSamplePos"].as_u64().unwrap();
    // Match the real host: startup needs >=24k decoded frames before StartAt.
    let lead=if consumed==0{4*48000}else{16384};
    if status["preparingAudio"]==true || decoded<consumed+lead{unsafe{command(h,"pullIndexed",json!({}));}}
    unsafe{sda_ios_render(h,left.as_mut_ptr(),right.as_mut_ptr(),512)};
    if left.iter().chain(&right).any(|v|v.abs()>1e-6){audible=true;break;}
    std::thread::sleep(Duration::from_millis(1));
   }
   assert!(audible,"switch {index} to {codec} produced no sound");
   eprintln!("Actual track switch {index} to {codec}: {:?}",start.elapsed());
  }
 }
 #[test] fn indexed_seek_reaches_actual_output_callback_without_old_audio(){
  let Ok(file)=std::env::var("SDA_ATMOS_SEEK_FILE")else{return;};let Ok(hrtf)=std::env::var("SDA_SEEK_HRTF")else{return;};
  let config=CString::new(r#"{"sampleRate":48000,"outputChannels":2,"layout":"7.1.4","sourceCodec":"eac3","directObjectHrtf":true,"directionalHrtf":true,"objectRendering":true}"#).unwrap();let hrtf=CString::new(hrtf).unwrap();let mut error=std::ptr::null_mut();let h=unsafe{sda_ios_create(config.as_ptr(),hrtf.as_ptr(),&mut error)};
  if h.is_null(){panic!("{}",unsafe{CStr::from_ptr(error)}.to_string_lossy());}
  struct Close(*mut std::ffi::c_void);impl Drop for Close{fn drop(&mut self){unsafe{sda_ios_close(self.0)}}}let _close=Close(h);
  unsafe{command(h,"openIndexed",json!({"path":file,"codec":"eac3"}));}
  let mut left=[0f32;512];let mut right=[0f32;512];
  for target in [100013u64,20017,150233]{
   let started=Instant::now();unsafe{command(h,"seek",json!({"positionMs":target}));command(h,"pause",json!({"paused":false}));}
   let mut audible=false;
   while started.elapsed()<Duration::from_secs(5){
    let status=unsafe{command(h,"status",json!({}))};let decoded=status["decodedSamplePos"].as_u64().unwrap();let consumed=status["consumedSamplePos"].as_u64().unwrap();
    if decoded<consumed+16384{unsafe{command(h,"pullIndexed",json!({}));}}
    unsafe{sda_ios_render(h,left.as_mut_ptr(),right.as_mut_ptr(),512)};
    if left.iter().chain(&right).any(|v|v.abs()>1e-5){let status=unsafe{command(h,"status",json!({}))};let consumed=status["consumedSamplePos"].as_u64().unwrap();assert!(consumed>=target*48&&consumed<=target*48+2048,"old or preroll audio reached callback: {consumed} at {target}");let objects=unsafe{command(h,"objects",json!({}))};assert!(!objects.as_object().unwrap().is_empty(),"positioned objects must recover after seeking to {target}");assert_eq!(status["paused"],false,"restarted audio must publish running status before any user pause");audible=true;break;}
    std::thread::sleep(Duration::from_millis(1));
   }
   eprintln!("Actual native callback seek {target} ms: {:?}",started.elapsed());assert!(audible,"no actual audible callback after seek");
   let activity_deadline=Instant::now()+Duration::from_secs(2);
   loop {
    let status=unsafe{command(h,"status",json!({}))};
    if status["soundingObjectIds"].as_array().is_some_and(|ids|!ids.is_empty()){break;}
    assert!(Instant::now()<activity_deadline,"audible object positions exist but activity never recovered without pause/resume: {status}");
    let decoded=status["decodedSamplePos"].as_u64().unwrap();let consumed=status["consumedSamplePos"].as_u64().unwrap();
    if decoded<consumed+16384{unsafe{command(h,"pullIndexed",json!({}));}}
    unsafe{sda_ios_render(h,left.as_mut_ptr(),right.as_mut_ptr(),512)};std::thread::sleep(Duration::from_millis(2));
   }

  }
  unsafe{command(h,"pause",json!({"paused":true}));command(h,"seek",json!({"positionMs":30000}));command(h,"seek",json!({"positionMs":90000}));}
  for _ in 0..8{unsafe{command(h,"pullIndexed",json!({}));sda_ios_render(h,left.as_mut_ptr(),right.as_mut_ptr(),512)};assert!(left.iter().chain(&right).all(|v|*v==0.));}
  let deadline=Instant::now()+Duration::from_secs(2);
  let status=loop{let status=unsafe{command(h,"status",json!({}))};if status["paused"]==true{break status;}assert!(Instant::now()<deadline,"paused seek was not applied");std::thread::sleep(Duration::from_millis(2));};
  assert_eq!(status["consumedSamplePos"],90000u64*48);
 }
}

/// Native compressed MPEG-H file extraction; unsupported containers return null.
#[no_mangle]
pub unsafe extern "C" fn sda_ios_extract_mpegh_mp4(source:*const c_char,output:*const c_char)->*mut c_char {
    guarded(|| serde_json::to_value(crate::mp4_extract::extract(unsafe{text(source)?},unsafe{text(output)?})?).map_err(|e|e.to_string()))
}
