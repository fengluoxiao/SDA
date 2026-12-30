//! JNI boundary for the Android host (plan T2.4 first slice). Exported for
//! `com.sda.nativebridge.SdaEngine`; keeps the handle as a raw `MobileEngine`
//! pointer (long). PCM never crosses this boundary — hosts only see metadata
//! (`DecodeStatus`) and the playback watermark.

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jbyteArray, jdouble, jint, jlong};
use jni::JNIEnv;

use crate::{EngineConfig, MobileEngine};

pub(crate) fn android_log(message: &str) {
    extern "C" {
        fn __android_log_write(prio: i32, tag: *const u8, text: *const u8) -> i32;
    }
    let tag = b"SdaEngine\0".to_vec();
    let mut text = message.as_bytes().to_vec();
    text.push(0);
    unsafe {
        __android_log_write(4, tag.as_ptr(), text.as_ptr());
    }
}

fn take_engine(ptr: jlong) -> Option<&'static mut MobileEngine> {
    if ptr == 0 {
        None
    } else {
        Some(unsafe { &mut *(ptr as *mut MobileEngine) })
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetRoom(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        take_engine(ptr).ok_or("engine unavailable")?.set_room(&path)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetNearField(
    env: JNIEnv, _class: JClass, ptr: jlong, enabled: jni::sys::jboolean, scale: jni::sys::jfloat,
) -> jni::sys::jstring {
    let result = take_engine(ptr).ok_or("engine unavailable".to_string())
        .and_then(|engine| engine.set_near_field(enabled != 0, scale));
    env.new_string(result.err().unwrap_or_default()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetBinauralEnabled(
    _env: JNIEnv, _class: JClass, ptr: jlong, enabled: jni::sys::jboolean,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.set_binaural_enabled(enabled != 0).map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetObjectRendering(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
    direct: jni::sys::jboolean,
    directional: jni::sys::jboolean,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.set_object_rendering(direct != 0, directional != 0).map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetHrtfPreset(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString,
    wet: jni::sys::jfloat, direct: jni::sys::jboolean, directional: jni::sys::jboolean,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        take_engine(ptr).ok_or("engine unavailable")?
            .set_hrtf_preset(&path, wet, direct != 0, directional != 0)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetReferenceMonitor(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString, id: JString,
    gain: jni::sys::jfloat,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        let id: String = env.get_string(&id).map_err(|e| e.to_string())?.into();
        take_engine(ptr).ok_or("engine unavailable")?.set_reference_monitor(&path, &id, gain)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// App-private, integrity-checked runtime directory; preparation never blocks rendering.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeConfigureAcceleration(
    mut env: JNIEnv, _class: JClass, directory: JString, sdk: jint, preparation: JString,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let directory: String = env.get_string(&directory).map_err(|e|e.to_string())?.into();
        let preparation: String = env.get_string(&preparation).map_err(|e|e.to_string())?.into();
        sda_native_renderer::spectral_accelerator::configure_android_runtime(&directory, sdk.max(0) as u32, &preparation)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// `nativeInit(configJson: String, hrtfPath: String): Long` — engine handle,
/// or 0 on failure. Empty `hrtfPath` skips HRTF (renders without
/// spatialization rather than failing).
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    config_json: JString,
    hrtf_path: JString,
) -> jlong {
    let config: String = match env.get_string(&config_json) {
        Ok(value) => value.into(),
        Err(_) => return 0,
    };
    let hrtf: String = match env.get_string(&hrtf_path) {
        Ok(value) => value.into(),
        Err(_) => return 0,
    };
    let headphone_id=serde_json::from_str::<serde_json::Value>(&config).ok().and_then(|v|v["headphoneService"].as_u64());
    let config: EngineConfig = match serde_json::from_str(&config) {
        Ok(value) => value,
        Err(error) => {
            android_log(&format!("config parse failed: {error}"));
            return 0;
        }
    };
    match MobileEngine::new(config, None) {
        Ok(mut engine) => {
            if let Some(id)=headphone_id {if let Err(error)=engine.connect_headphone_service(id){set_init_error(&error);return 0;}}
            if !hrtf.is_empty() {
                if let Err(error) = engine.load_hrtf(&hrtf) {
                    android_log(&format!("hrtf load failed: {error}"));
                    set_init_error(&error);
                    return 0;
                }
            }
            set_init_error("");
            Box::into_raw(Box::new(engine)) as jlong
        }
        Err(error) => {
            set_init_error(&error);
            0
        }
    }
}

fn init_error() -> &'static std::sync::Mutex<String> {
    static ERROR: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();
    ERROR.get_or_init(|| std::sync::Mutex::new(String::new()))
}

fn set_init_error(message: &str) {
    *init_error().lock().unwrap() = message.to_string();
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeInitError(
    mut env: JNIEnv,
    _class: JClass,
) -> jni::sys::jstring {
    let message = init_error().lock().unwrap().clone();
    env.new_string(message).map(|value| value.into_raw()).unwrap_or_else(|_| std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHrtfLoaded(
    _env: JNIEnv, _class: JClass, ptr: jlong,
) -> jni::sys::jboolean {
    take_engine(ptr).map(|engine| engine.hrtf_loaded() as u8).unwrap_or(0)
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeOpenMpegh(
    _env: JNIEnv, _class: JClass, ptr: jlong,
) -> jint {
    match take_engine(ptr).ok_or_else(|| "invalid engine".to_string()).and_then(|engine| engine.open_mpegh()) {
        Ok(()) => { set_last_error(""); 0 },
        Err(error) => { set_last_error(&error); -1 },
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeOpenMp3(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString,
) -> jint {
    let path: String = match env.get_string(&path) { Ok(value) => value.into(), Err(_) => return -1 };
    match take_engine(ptr).ok_or_else(|| "invalid engine".to_string()).and_then(|engine| engine.open_mp3(&path)) {
        Ok(rate) => { set_last_error(""); rate as jint },
        Err(error) => { set_last_error(&error); -1 },
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePullMp3(
    _env: JNIEnv, _class: JClass, ptr: jlong, max_frames: jint,
) -> jint {
    match take_engine(ptr).ok_or_else(|| "invalid engine".to_string()).and_then(|engine| engine.pull_mp3(max_frames.max(0) as usize)) {
        Ok((frames, eof)) => {
            set_last_error("");
            if eof && frames == 0 { -4 } else { frames.min(i32::MAX as usize) as jint }
        },
        Err(error) => { set_last_error(&error); -1 },
    }
}

fn last_error() -> &'static std::sync::Mutex<String> {
    static ERROR: std::sync::OnceLock<std::sync::Mutex<String>> = std::sync::OnceLock::new();
    ERROR.get_or_init(|| std::sync::Mutex::new(String::new()))
}

fn set_last_error(message: &str) {
    *last_error().lock().unwrap() = message.to_string();
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeLastError(
    mut env: JNIEnv, _class: JClass,
) -> jni::sys::jstring {
    let message = last_error().lock().unwrap().clone();
    env.new_string(message).map(|value| value.into_raw()).unwrap_or_else(|_| std::ptr::null_mut())
}

/// `nativeObjects(ptr: Long): String` — presentation-clock object metadata.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeObjects(
    mut env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) -> jni::sys::jstring {
    let json = take_engine(ptr)
        .and_then(|engine| serde_json::to_string(&engine.object_snapshot()).ok())
        .unwrap_or_else(|| "{}".to_string());
    env.new_string(json).map(|value| value.into_raw()).unwrap_or_else(|_| std::ptr::null_mut())
}

/// `nativeSetHeadYaw(ptr: Long, degrees: Float): Int`
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetHeadYaw(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
    degrees: jni::sys::jfloat,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.set_head_yaw_degrees(degrees).map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

/// `nativeResetHeadPose(ptr: Long): Int`
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeResetHeadPose(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.reset_head_pose().map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

/// `nativeStart(ptr: Long): Int` — 0 on success.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeStart(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => match engine.start_android() {
            Ok(()) => {
                set_last_error("");
                0
            }
            Err(error) => {
                android_log(&format!("AAudio startup failed: {error}"));
                set_last_error(&error);
                -1
            }
        },
        None => -2,
    }
}

/// `nativeFeed(ptr: Long, bytes: ByteArray): Int` — decoded frame count, or
/// negative on error.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeFeed(
    mut env: JNIEnv,
    _class: JClass,
    ptr: jlong,
    bytes: jbyteArray,
) -> jint {
    let Some(engine) = take_engine(ptr) else {
        return -2;
    };
    let array = unsafe { JByteArray::from_raw(bytes) };
    let data = match env.convert_byte_array(&array) {
        Ok(value) => value,
        Err(_) => return -3,
    };
    match engine.feed(&data) {
        Ok(status) => status.frames_pushed as jint,
        Err(error) => {
            set_last_error(&error);
            android_log(&format!("feed failed: {error}"));
            -1
        },
    }
}

/// Cached read-only inventory, probed once on an independent control thread.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeAccelerators(
    env: JNIEnv, _class: JClass,
) -> jni::sys::jstring {
    env.new_string(crate::accelerator_inventory::status()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Called by the media-control executor, outside the playback engine lock.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeRefreshCpuBudget(
    _env: JNIEnv, _class: JClass,
) -> jint {
    let budget=sda_native_renderer::cpu_budget::refresh();
    sda_native_renderer::android_audio_cpu::refresh();
    budget as jint
}

/// Platform thermal hints, sampled on the control executor, never on an audio callback.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeUpdateAudioComputePressure(
    _env: JNIEnv, _class: JClass, status: jint, headroom: jni::sys::jfloat,
 ) {
    sda_native_renderer::spectral_accelerator::cooperation::thermal(status,headroom);
    sda_native_renderer::spectral_accelerator::cooperation::frequency_ceiling(sda_native_renderer::android_audio_cpu::frequency_ceiling_ppm());
}

/// Decoder placement is configured once by the owning Java feed thread.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePrepareDecoderThread(
    env: JNIEnv, _class: JClass,
) -> jni::sys::jstring {
    let policy=sda_native_renderer::android_audio_cpu::enter("decoder");
    env.new_string(policy.to_string()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// `nativeStatus(ptr: Long): String` — PlaybackStatus JSON for host-side
/// feed pacing (fifo watermark).
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeStatus(
    mut env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) -> jni::sys::jstring {
    let fallback = "".to_string();
    let json = match take_engine(ptr) {
        Some(engine) => serde_json::to_string(&engine.playback_status())
            .unwrap_or_else(|_| fallback.clone()),
        None => fallback.clone(),
    };
    env.new_string(json)
        .map(|value| value.into_raw())
        .unwrap_or_else(|_| std::ptr::null_mut())
}

/// `nativeFinish(ptr: Long): Int` — drains the decoder's final frame.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeFinish(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => match engine.finish() { Ok(status) => status.frames_pushed as jint, Err(error) => { set_last_error(&error); -1 } },
        None => -2,
    }
}

/// `nativePause(ptr: Long, paused: Boolean): Int`
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePause(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
    paused: jni::sys::jboolean,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.set_paused(paused != 0).map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

/// `nativeSetVolume(ptr: Long, volume: Float): Int`
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetVolume(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
    volume: jni::sys::jfloat,
) -> jint {
    match take_engine(ptr) {
        Some(engine) => engine.set_volume(volume).map(|_| 0).unwrap_or(-1),
        None => -2,
    }
}

/// `nativeClose(ptr: Long)`
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeClose(
    _env: JNIEnv,
    _class: JClass,
    ptr: jlong,
) {
    if ptr != 0 {
        drop(unsafe { Box::from_raw(ptr as *mut MobileEngine) });
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetAppleLoudness(
    env: JNIEnv, _class: JClass, ptr: jlong, enabled: jni::sys::jboolean,
) -> jni::sys::jstring {
    let result=take_engine(ptr).ok_or("engine unavailable".to_string()).and_then(|engine|engine.set_apple_loudness(enabled!=0));
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetVolumeBalance(
    env: JNIEnv, _class: JClass, ptr: jlong, enabled: jni::sys::jboolean,
) -> jni::sys::jstring {
    let result=take_engine(ptr).ok_or("engine unavailable".to_string()).and_then(|engine|engine.set_volume_balance(enabled!=0));
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetMeasuredLoudness(
    mut env: JNIEnv, _class: JClass, ptr: jlong, json: JString,
) -> jni::sys::jstring {
    let result=(|| -> Result<(),String> {
        let json: String=env.get_string(&json).map_err(|e|e.to_string())?.into();
        take_engine(ptr).ok_or("engine unavailable")?.set_measured_loudness(&json)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
/// Read bounded MP4 programme-loudness metadata and install it on an engine
/// that has not received audio yet. Missing metadata is valid and leaves the
/// shared fixed source trim in effect.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeLoadProgrammeLoudness(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString, codec: JString,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        let codec: String = env.get_string(&codec).map_err(|e| e.to_string())?.into();
        if !matches!(codec.as_str(), "ac3"|"eac3"|"ac4"|"av3a"|"truehd"|"mlpa"|"alac"|"mpegh") {
            return Err(format!("unsupported programme loudness codec: {codec}"));
        }
        let engine = take_engine(ptr).ok_or("engine unavailable")?;
        let lufs = crate::mp4_extract::programme_loudness(std::path::Path::new(&path), &codec);
        engine.set_programme_loudness(lufs)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
/// Install one source-file loudness scalar before any PCM is submitted.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetProgrammeLoudness(
    _env: JNIEnv, _class: JClass, ptr: jlong, lufs: jdouble,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let engine=take_engine(ptr).ok_or("engine unavailable")?;
        engine.set_programme_loudness(Some(lufs))
    })();
    _env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeCompleteLoudness(
    env: JNIEnv, _class: JClass, ptr: jlong,
) -> jni::sys::jstring {
    let json=take_engine(ptr).map_or_else(||"null".into(),|engine|engine.complete_loudness_json());
    env.new_string(json).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}


// Filter preparation deliberately takes no engine pointer: Android performs it
// outside nativeLock, then validates track generation before applying the result.
type PreparedAndroidCues = Option<sda_native_renderer::live_spatial_cues::PreparedCueUpdate>;
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePrepareSpatialCues(
    mut env: JNIEnv, _class: JClass, path: JString, layout: JString, gain: jni::sys::jfloat,
    diffuse_field_tuning: jni::sys::jboolean,
    per_source_diffuse_field: jni::sys::jboolean,
) -> jlong {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let path: String = env.get_string(&path).map_err(|e|e.to_string())?.into();
        let layout: String = env.get_string(&layout).map_err(|e|e.to_string())?.into();
        sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_with_diffuse_field_mode(
            &path,
            &layout,
            gain,
            diffuse_field_tuning != 0,
            per_source_diffuse_field != 0,
        )
    })).unwrap_or_else(|_|Err("spatial cue preparation failed".into()));
    match result {
        Ok(update) => Box::into_raw(Box::new(Some(update))) as jlong,
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); 0 }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePrepareReferenceMonitor(
    mut env: JNIEnv, _class: JClass, path: JString, layout: JString, id: JString, gain: jni::sys::jfloat,
    diffuse_field_tuning: jni::sys::jboolean,
    per_source_diffuse_field: jni::sys::jboolean,
) -> jlong {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let path: String = env.get_string(&path).map_err(|e|e.to_string())?.into();
        let layout: String = env.get_string(&layout).map_err(|e|e.to_string())?.into();
        let id: String = env.get_string(&id).map_err(|e|e.to_string())?.into();
        sda_native_renderer::live_spatial_cues::PreparedCueUpdate::load_reference_with_diffuse_field_mode(
            &path,
            &layout,
            &id,
            gain,
            diffuse_field_tuning != 0,
            per_source_diffuse_field != 0,
        )
    })).unwrap_or_else(|_|Err("reference-room preparation failed".into()));
    match result {
        Ok(update) => Box::into_raw(Box::new(Some(update))) as jlong,
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); 0 }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeApplySpatialCues(
    env: JNIEnv, _class: JClass, ptr: jlong, prepared: jlong,
) -> jni::sys::jstring {
    let result = (|| -> Result<(), String> {
        let engine = take_engine(ptr).ok_or("engine unavailable")?;
        if prepared == 0 {return Err("missing prepared spatial cues".into());}
        let update = unsafe { &mut *(prepared as *mut PreparedAndroidCues) };
        engine.apply_spatial_cue_update(update.take().ok_or("spatial cues already consumed")?)
    })();
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeFreeSpatialCues(
    _env: JNIEnv, _class: JClass, prepared: jlong,
) {
    if prepared != 0 {drop(unsafe {Box::from_raw(prepared as *mut PreparedAndroidCues)});}
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetListeningProfile(
    mut env: JNIEnv, _class: JClass, ptr: jlong, json: JString,
) -> jni::sys::jstring {
    let result=(|| {let json:String=env.get_string(&json).map_err(|e|e.to_string())?.into();take_engine(ptr).ok_or("engine unavailable".to_string())?.set_listening_profile(&json)})();
    env.new_string(result.err().unwrap_or_default()).unwrap().into_raw()
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSetSpatialEnhancement(
    env: JNIEnv, _class: JClass, ptr: jlong, enabled: jni::sys::jboolean,
) -> jni::sys::jstring {
    let result=take_engine(ptr).ok_or("engine unavailable".to_string()).and_then(|e|e.set_spatial_enhancement(enabled!=0));
    env.new_string(result.err().unwrap_or_default()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeOpenAlac(
    mut env: JNIEnv, _class: JClass, ptr: jlong, path: JString,
) -> jint {
    let result = (|| -> Result<u32, String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        take_engine(ptr).ok_or("engine unavailable")?.open_alac(&path)
    })();
    match result { Ok(rate) => { set_last_error(""); rate as jint }, Err(error) => { set_last_error(&error); -1 } }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeIsAlac(
    mut env: JNIEnv, _class: JClass, path: JString,
) -> jni::sys::jboolean {
    let path: Result<String, _> = env.get_string(&path).map(Into::into);
    path.ok().is_some_and(|path| crate::mp3::Mp3FileDecoder::open_alac(path).is_ok()) as jni::sys::jboolean
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePullAlac(
    _env: JNIEnv, _class: JClass, ptr: jlong, max_frames: jint, upmix: jni::sys::jboolean,
) -> jint {
    match take_engine(ptr).ok_or("engine unavailable".to_string()).and_then(|engine| engine.pull_alac(max_frames.max(1) as usize, upmix != 0)) {
        Ok((frames, eof)) => { set_last_error(""); if eof && frames == 0 { -4 } else { frames as jint } },
        Err(error) => { set_last_error(&error); -1 }
    }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeIsSdar(mut env:JNIEnv,_class:JClass,path:JString)->jni::sys::jboolean {
 let path:Result<String,_>=env.get_string(&path).map(Into::into);path.ok().is_some_and(sda_format::BedFile::is_sda)as jni::sys::jboolean
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeOpenSdar(mut env:JNIEnv,_class:JClass,ptr:jlong,path:JString,temp:JString)->jint {
 let result=(||->Result<u32,String>{let path:String=env.get_string(&path).map_err(|e|e.to_string())?.into();let temp:String=env.get_string(&temp).map_err(|e|e.to_string())?.into();take_engine(ptr).ok_or("engine unavailable")?.open_sdar(&path,Some(&temp))})();match result{Ok(rate)=>{set_last_error("");rate as jint},Err(error)=>{set_last_error(&error);-1}}
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePullSdar(_env:JNIEnv,_class:JClass,ptr:jlong,max_frames:jint)->jint {
 match take_engine(ptr).ok_or("engine unavailable".to_string()).and_then(|engine|engine.pull_sdar(max_frames.max(1)as usize)){Ok((frames,eof))=>{set_last_error("");if eof&&frames==0{-4}else{frames as jint}},Err(error)=>{set_last_error(&error);-1}}
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSdarInfo(env:JNIEnv,_class:JClass,ptr:jlong)->jni::sys::jstring {
 let text=take_engine(ptr).map(|e|e.sdar_info().to_string()).unwrap_or_else(||"null".into());env.new_string(text).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSdarMetadata(mut env:JNIEnv,_class:JClass,path:JString)->jni::sys::jstring {
 let result=(||->Result<String,String>{let path:String=env.get_string(&path).map_err(|e|e.to_string())?.into();if !sda_format::BedFile::is_sda(&path){return Ok("null".into());}Ok(sda_format::metadata::track_metadata(path)?.to_string())})();
 let text=match result{Ok(text)=>text,Err(error)=>serde_json::json!({"error":error}).to_string()};env.new_string(text).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

// File analysis is owned by the feeder and stays outside the playback mutex.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeStereoReferenceCreate(mut env: JNIEnv, _class: JClass, path: JString, alac: jni::sys::jboolean) -> jlong {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        crate::stereo_reference::FreshStereoReference::open(path, alac != 0)
    })).unwrap_or_else(|_| Err("stereo reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)) as jlong,
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); 0 }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeAv3aReferenceCreate(mut env: JNIEnv, _class: JClass, path: JString) -> jlong {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        crate::av3a_reference::open(path)
    })).unwrap_or_else(|_| Err("Audio Vivid reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)) as jlong,
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); 0 }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeAv3aReferenceCreateWithHrtf(mut env: JNIEnv, _class: JClass, path: JString, hrtf: JString) -> jlong {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        let path: String = env.get_string(&path).map_err(|e| e.to_string())?.into();
        let hrtf:String=env.get_string(&hrtf).map_err(|e|e.to_string())?.into();
        crate::av3a_reference::open_with_hrtf(path,hrtf)
    })).unwrap_or_else(|_| Err("Audio Vivid reference initialization failed".into()));
    match result {
        Ok(reference) => Box::into_raw(Box::new(reference)) as jlong,
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); 0 }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeStereoReferenceStep(mut env: JNIEnv, _class: JClass, reference: jlong) -> jni::sys::jstring {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_, String> {
        if reference == 0 { return Err("stereo reference unavailable".into()); }
        let reference = unsafe { &mut *(reference as *mut crate::stereo_reference::FreshStereoReference) };
        serde_json::to_string(&reference.step(65536)?).map_err(|e| e.to_string())
    })).unwrap_or_else(|_| Err("stereo reference analysis failed".into()));
    match result {
        Ok(json) => env.new_string(json).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
        Err(error) => { let _ = env.throw_new("java/lang/IllegalStateException", error); std::ptr::null_mut() }
    }
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeStereoReferenceClose(_env: JNIEnv, _class: JClass, reference: jlong) {
    if reference != 0 { drop(unsafe { Box::from_raw(reference as *mut crate::stereo_reference::FreshStereoReference) }); }
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeOpenIndexed(mut env:JNIEnv,_class:JClass,ptr:jlong,path:JString,codec:JString)->jni::sys::jstring {
 let value=(||->Result<serde_json::Value,String>{let path:String=env.get_string(&path).map_err(|e|e.to_string())?.into();let codec:String=env.get_string(&codec).map_err(|e|e.to_string())?.into();let e=take_engine(ptr).ok_or("engine unavailable")?;Ok(serde_json::json!({"durationMs":e.open_packet_file(&path,&codec)?,"seekable":true}))})();
 let text=match value{Ok(v)=>v.to_string(),Err(error)=>serde_json::json!({"error":error}).to_string()};env.new_string(text).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativePullIndexed(env:JNIEnv,_class:JClass,ptr:jlong,max:jint)->jni::sys::jstring {
 let value=(||->Result<serde_json::Value,String>{let e=take_engine(ptr).ok_or("engine unavailable")?;let(frames,eof)=e.pull_packet_file(max.max(1)as usize)?;Ok(serde_json::json!({"frames":frames,"eof":eof,"bytes":e.compressed_input_bytes}))})();
 let text=match value{Ok(v)=>v.to_string(),Err(error)=>serde_json::json!({"error":error}).to_string()};env.new_string(text).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeSeekTo(env:JNIEnv,_class:JClass,ptr:jlong,ms:jni::sys::jdouble,origin:jlong)->jni::sys::jstring {
 let value=(||->Result<serde_json::Value,String>{if !ms.is_finite()||ms<0.{return Err("invalid seek time".into());}let e=take_engine(ptr).ok_or("engine unavailable")?;if origin>=0{e.seek_stream(origin as u64,(ms*48.)as u64)?;}else{e.seek(ms as u64)?;}Ok(serde_json::json!({"positionMs":ms}))})();
 let text=match value{Ok(v)=>v.to_string(),Err(error)=>serde_json::json!({"error":error}).to_string()};env.new_string(text).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}

#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeExtractMpeghMp4(mut env:JNIEnv,_class:JClass,source:JString,output:JString)->jni::sys::jstring {
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<String,String> {
        let source:String=env.get_string(&source).map_err(|e|e.to_string())?.into();
        let output:String=env.get_string(&output).map_err(|e|e.to_string())?.into();
        serde_json::to_string(&crate::mp4_extract::extract(source,output)?).map_err(|e|e.to_string())
    })).unwrap_or_else(|_|Err("MPEG-H extraction failed".into()));
    match result {Ok(json)=>env.new_string(json).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut()),Err(error)=>{let _=env.throw_new("java/lang/IllegalStateException",error);std::ptr::null_mut()}}
}

/// Return a source-file loudness scalar from MP4 metadata only. `null` means
/// the selected audio track has no supported tag; no PCM is decoded or cached.
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeProgrammeLoudness(
    mut env: JNIEnv, _class: JClass, path: JString, codec: JString,
) -> jni::sys::jstring {
    let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Option<f64> {
        let path: String = env.get_string(&path).ok()?.into();
        let codec: String = env.get_string(&codec).ok()?.into();
        if !matches!(codec.as_str(), "mha1" | "mhm1" | "mpegh" | "av3a" | "ac-4" | "ac4") {
            return None;
        }
        crate::mp4_extract::programme_loudness(std::path::Path::new(&path), &codec)
    }))
    .unwrap_or(None);
    let text = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
    env.new_string(text).map(|value| value.into_raw()).unwrap_or(std::ptr::null_mut())
}

fn headphone_jni_reply(env:&mut JNIEnv,result:Result<serde_json::Value,String>)->jni::sys::jstring {
    let value=match result{Ok(value)=>serde_json::json!({"ok":true,"value":value}),Err(error)=>serde_json::json!({"ok":false,"error":error})};
    env.new_string(value.to_string()).map(|s|s.into_raw()).unwrap_or(std::ptr::null_mut())
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHeadphoneCreate(mut env:JNIEnv,_class:JClass,root:JString)->jlong {
    let result=(||{let path:String=env.get_string(&root).map_err(|e|e.to_string())?.into();let path=std::ffi::CString::new(path).map_err(|e|e.to_string())?;Ok::<_,String>(unsafe{crate::headphone::sda_headphone_create(path.as_ptr())})})();
    result.unwrap_or(0) as jlong
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHeadphoneCommand(mut env:JNIEnv,_class:JClass,id:jlong,op:JString,args:JString)->jni::sys::jstring {
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let op:String=env.get_string(&op).map_err(|e|e.to_string())?.into();
        let args:String=env.get_string(&args).map_err(|e|e.to_string())?.into();
        crate::headphone::get(id as u64)?.operation(&op,sda_headphone::strict_json(args.as_bytes())?)
    })).unwrap_or_else(|_|Err("native headphone command panic".into()));headphone_jni_reply(&mut env,result)
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHeadphoneImport(mut env:JNIEnv,_class:JClass,id:jlong,bytes:JByteArray)->jni::sys::jstring {
    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        let length=env.get_array_length(&bytes).map_err(|e|e.to_string())? as usize;
        if length>sda_headphone::MAX_BYTES{return Err("invalid_bounds: file size".into());}
        let bytes=env.convert_byte_array(&bytes).map_err(|e|e.to_string())?;
        crate::headphone::get(id as u64)?.import_bytes(&bytes)
    })).unwrap_or_else(|_|Err("native headphone import panic".into()));headphone_jni_reply(&mut env,result)
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHeadphoneAttach(mut env:JNIEnv,_class:JClass,ptr:jlong,id:jlong)->jni::sys::jstring {
    let result=take_engine(ptr).ok_or("engine unavailable".into()).and_then(|engine|engine.connect_headphone_service(id as u64)).map(|_|serde_json::json!({}));headphone_jni_reply(&mut env,result)
}
#[no_mangle]
pub extern "system" fn Java_com_sda_nativebridge_SdaEngine_nativeHeadphoneClose(_env:JNIEnv,_class:JClass,id:jlong){crate::headphone::sda_headphone_destroy(id as u64);}
