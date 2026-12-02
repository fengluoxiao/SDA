import Foundation
import AVFoundation
import MediaPlayer
import CryptoKit
import AudioToolbox
import UIKit
import CoreMotion
import simd

enum SdaError: LocalizedError {
 case message(String)
 var errorDescription: String? { if case let .message(text) = self { return text }; return nil }

}

final class SdaPlayer {
 var renderingSelectionEpoch = 0
 let lock = NSRecursiveLock()
 let feeder = DispatchQueue(label: "sda.ios.decode", qos: .userInitiated)
 var handle: UnsafeMutableRawPointer?
 var alacActive = false
 var alacUpmixActive = false
 var systemSpatial: SystemSpatial360?
 var hasPlayback: Bool { handle != nil || systemSpatial != nil }
 var audio: AVAudioEngine?
 var source: AVAudioSourceNode?
 private struct StereoSourceIdentity: Equatable {
  let path: String; let bytes: UInt64; let modified: Date
 }
 private var loadedProgrammeReferences: [String:(StereoSourceIdentity,String)] = [:]
 private lazy var programme360References = Programme360References(prefs)
 var stereoImportGeneration = 0
 #if targetEnvironment(simulator)
 var ciProgrammeAnalyses=0
 #endif
 private func stereoSourceIdentity(_ path: String) throws -> StereoSourceIdentity {
  let attrs = try FileManager.default.attributesOfItem(atPath:path)
  return StereoSourceIdentity(path:URL(fileURLWithPath:path).standardizedFileURL.path,
   bytes:(attrs[.size] as? NSNumber)?.uint64Value ?? 0, modified:attrs[.modificationDate] as? Date ?? .distantPast)
 }
 // Queue changes release parameters for sources no longer loaded; no audio is retained.
 func retainProgrammeReferences() {
  let hashes=Set(playbackQueue.compactMap { $0["hash"] as? String }).union([trackHash])
  loadedProgrammeReferences=loadedProgrammeReferences.filter { hashes.contains($0.key) }
 }
 func clearPreparedStereoReferences() { stereoImportGeneration += 1; loadedProgrammeReferences.removeAll() }
 var uncommittedRetained: Set<String> = []
 var playbackQueue: [[String:Any]] = []
 var playbackMode = "sequence"
 var playbackYaw: Double = 0
 lazy var headphoneMotion = CMHeadphoneMotionManager()
 let motionQueue: OperationQueue = {
  let queue = OperationQueue(); queue.name = "sda.ios.head-motion"; queue.maxConcurrentOperationCount = 1; queue.qualityOfService = .userInteractive
  return queue
 }()
 var motionSession = 0
 var motionReferenceAfter: TimeInterval = 0
 var motionLastSample: TimeInterval = 0
 var motionCallbackCount = 0
 var motionBackgroundCallbackCount = 0
 var motionRetryAfter: TimeInterval = 0
 var motionRetryCount = 0
 var motionOriginPose: [Double]?
 var motionWarmSamples: [(time:TimeInterval, pose:[Double])] = []
 var motionNeutralApplied = false
 var motionWatchdog: DispatchSourceTimer?
 var headTrackingDetail = "未启用"
 var generation = 0
 var isPaused = false
 var done = false
 var failure: String?
 var failureDiagnostic: [String:Any] = [:]
 var compressedInputDiagnostic: [String:Any] = [:]
 var hrtfState = "空间渲染 · 等待播放加载"
 var layout = "7.1.4"
 var imports: [String: Mp4ImportSession] = [:]
 var observers: [NSObjectProtocol] = []
 var remoteTargets: [(MPRemoteCommand, Any)] = []
 var title = "SDA"
 var trackHash = ""
 var mediaInfo: [String:Any] = [:]
 var indexedPlayback = false
 var activeInput: CompressedInput?
 var activeMp3 = false
 var feedAlive = false
 var pendingSeek: Double?
 var resumeAfterSeek = false
 var sdarActive = false
 var duration: Double = 0
 var interruptionWasPlaying = false
 var sessionInterrupted = false
 var sessionActivationPending = false
 static func isTemporarySessionActivationError(_ error: NSError) -> Bool {
  error.domain == NSOSStatusErrorDomain && [560557684, 561017449].contains(error.code)
 }
 func activatePlaybackSession() throws -> Bool {
  do {
   try AVAudioSession.sharedInstance().setActive(true)
   sessionActivationPending = false
   return true
  } catch {
   guard Self.isTemporarySessionActivationError(error as NSError) else { throw error }
   sessionActivationPending = true
   recordPlaybackEvent("sessionActivationDeferred", detail:String(describing:error))
   return false
  }
 }
 var inBackground = false
 var backgroundTransitions = 0
 var recoveringOutput = false
 var outputWatchdog = OutputCallbackWatchdog()
 var preparationLease: PlaybackPreparationLease?
 var preparationSerial = 0
 var playbackEvents: [[String:Any]] = []
 let prefs = UserDefaults.standard
 let diagnostics = RemoteDiagnostics()
 var diagnosticMotion: [String:Any] = [:]
 var referencePreparationDiagnostics: [[String:Any]] = []
 func recordReferencePreparation(_ native: [String:Any], elapsed: Double, av3a: Bool, reused: Bool) {
  locked {
   referencePreparationDiagnostics.append(["time":Date().timeIntervalSince1970,"codec":av3a ? "av3a" : "stereo",
    "hostElapsedSeconds":elapsed,"reusedCurrentProgramme":reused,"native":native])
   if referencePreparationDiagnostics.count > 16 { referencePreparationDiagnostics.removeFirst(referencePreparationDiagnostics.count-16) }
  }
 }
 func locked<T>(_ work: () throws -> T) rethrows -> T { lock.lock(); defer { lock.unlock() }; return try work() }
 func json(_ value: Any) throws -> String { String(decoding: try JSONSerialization.data(withJSONObject: value, options: [.fragmentsAllowed]), as: UTF8.self) }
 func decodeReply(_ p: UnsafeMutablePointer<CChar>?) throws -> Any {
  guard let p else { throw SdaError.message("原生返回为空") }
  defer { sda_ios_string_free(p) }
  let data = Data(String(cString: p).utf8)
  guard let result = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw SdaError.message("原生返回无效") }
  guard result["ok"] as? Bool == true else { throw SdaError.message(result["error"] as? String ?? "原生引擎错误") }
  return result["value"] ?? NSNull()
 }
 func command(_ op: String, _ args: [String: Any] = [:]) throws -> Any {
  if let system = systemSpatial {
   switch op {
   // Status is queried by the feeder every ~20 ms. Do not serialize the
   // entire object graph here; explicit objects + the native 1 s tick drain
   // consumed events even when JS is suspended in the background.
   case "status":
    try system.pump()
    return outputRouteStatus(system.status())
   case "objects": return try system.objects(decodeReply)
   case "appleLoudness": system.setAppleLoudness(args["enabled"] as? Bool ?? false); return true
   case "balance": system.setBalance(args["enabled"] as? Bool ?? false); return true
   case "pause":
    system.setPaused(args["paused"] as? Bool ?? false)
    if !system.paused { try system.pump() }
    return true
   case "volume": system.renderer.volume = (args["volume"] as? NSNumber)?.floatValue ?? 1; return true
   case "finish": try system.feed(nil,finish:true,decodeReply:decodeReply); return ["errors":[]]
   case "loudness": return try json(decodeReply(sda_ios_speakers_measurement(system.decoder)))
   case "measured": try system.setMeasurement(args["json"] as? String ?? "",decodeReply:decodeReply); return true
   // Saved SDA preferences never enter the system-rendered path.
   case "yaw", "pose", "resetPose", "near", "room", "preset", "rendering": return ["bypassed":true]
   default: throw SdaError.message("系统空间音频不支持该命令: \(op)")
   }
  }
  guard let h = handle else { throw SdaError.message("引擎未启动") }
  let result = try decodeReply(sda_ios_command(h, op, try json(args)))
  if op == "status", var status = result as? [String:Any] {
   if alacActive { status["sourceCodec"] = "alac" }
   else if layout == "360RA-13" { status["sourceCodec"] = "mpegh" }
   // Other compressed codecs come from the decoder status; never overwrite them.
   status["alacUpmixActive"] = alacUpmixActive
   status["outputChannels"] = 2
   status["outputLayout"] = layout
   return outputRouteStatus(status)
  }
  return result
 }
 // One identity/clock/EOF observation. Separate bridge calls can straddle
 // native queue advancement, including repeat-one where the hash is unchanged.
 func playbackSnapshot(includeObjects: Bool) throws -> [String:Any] {
  try locked {
   var status=(hasPlayback ? try command("status") as? [String:Any] : nil) ?? [:]
   status["paused"]=isPaused
   let objects:Any=(includeObjects && hasPlayback && !done) ? try command("objects") : [String:Any]()
   return ["generation":generation,"trackHash":trackHash,"hasPlayback":hasPlayback,
    "feedDone":done,"feedError":(failure as Any?) ?? NSNull(),"durationMs":duration,
    "status":status,"objects":objects,"hrtfStatus":hrtfState]
  }
 }
 // Read-only device output facts, not source-file metadata or an analysis cache.
 func outputRouteStatus(_ input: [String:Any]) -> [String:Any] {
  var status = input
  let session = AVAudioSession.sharedInstance()
  status["hardwareSampleRate"] = session.sampleRate
  status["audioSessionCategory"] = session.category.rawValue
  status["audioSessionMode"] = session.mode.rawValue
  status["audioOutputPortTypes"] = session.currentRoute.outputs.map { $0.portType.rawValue }
  status["audioOutputUsesCallProfile"] = session.currentRoute.outputs.contains { $0.portType == .bluetoothHFP }
  return status
 }
 func assetRoot() throws -> URL {
  let moduleBundle = Bundle(for: SdaPlayer.self)
  guard let url = moduleBundle.url(forResource: "SdaCoreAssets", withExtension: "bundle") ?? Bundle.main.url(forResource: "SdaCoreAssets", withExtension: "bundle"),
        let bundle = Bundle(url: url), let root = bundle.resourceURL else { throw SdaError.message("iOS KU100 资源包缺失") }
  return root
 }
 func spatialCueDb() -> Double {
  let value = (prefs.object(forKey:"sda.spatialCueDb") as? NSNumber)?.doubleValue ?? -6
  return [0.0, -3, -6, -9, -12].contains(value) ? value : -6
 }
 func saveSpatialCueDb(_ db: Double) throws {
  guard [0.0, -3, -6, -9, -12].contains(db) else { throw SdaError.message("空间线索强度无效") }
  let snapshot: (Int, String, String, String, Int)? = try locked {
   renderingSelectionEpoch += 1
   guard handle != nil && systemSpatial == nil else { prefs.set(db, forKey:"sda.spatialCueDb"); return nil }
   return (generation, layout, try hrtfPath("dense"),savedRoom(),renderingSelectionEpoch)
  }
  guard let snapshot else { return }
  // Do not hold the playback/decoder lock during disk IO or FFT preparation.
  var error: UnsafeMutablePointer<CChar>?
  guard let prepared = sda_ios_prepare_reference(snapshot.2, snapshot.1, snapshot.3, Float(pow(10.0, db / 20.0)), &error) else {
   _ = try decodeReply(error); throw SdaError.message("空间线索准备失败")
  }
  defer { sda_ios_free_cues(prepared) }
  try locked {
   guard generation == snapshot.0, layout == snapshot.1, renderingSelectionEpoch == snapshot.4, let h = handle, systemSpatial == nil else {
    throw SdaError.message("播放曲目已切换，请重新选择空间线索强度")
   }
   _ = try decodeReply(sda_ios_apply_cues(h, prepared))
   prefs.set(db, forKey:"sda.spatialCueDb")
  }
 }
 func saveListeningProfile(_ json: String) throws {
  guard let data=json.data(using:.utf8), let values=try JSONSerialization.jsonObject(with:data) as? [String:Double],
   Set(values.keys)==Set(["rear","height","bassDb","trebleDb"]),
   ["rear","height"].allSatisfy({ values[$0]!.isFinite && (0.5...1.5).contains(values[$0]!) }),
   ["bassDb","trebleDb"].allSatisfy({ values[$0]!.isFinite && (-3.0...3.0).contains(values[$0]!) }) else { throw SdaError.message("试听参数超出范围") }
  if handle != nil && systemSpatial == nil { _ = try command("listeningProfile", ["json":json]) }
  prefs.set(json,forKey:"sda.listeningProfile")
 }
 func saveSpatialEnhancement(_ enabled: Bool) throws {
  if handle != nil && systemSpatial == nil { _ = try command("spatialEnhancement", ["enabled":enabled]) }
  prefs.set(enabled, forKey:"sda.spatialEnhancement")
 }
 func settings() -> [String: Any] {
  // The new default is shared across all four platforms, including existing installs.
  if prefs.integer(forKey:"sda.sharedResponseVersion") < 1 {
   prefs.set(true,forKey:"sda.spatialEnhancement")
   prefs.set(true,forKey:"sda.direct")
   prefs.set(true,forKey:"sda.directional")
   prefs.set(false,forKey:"sda.systemSpatialStereo")
   prefs.set(false,forKey:"sda.systemSpatial360RA")
   prefs.set(1,forKey:"sda.sharedResponseVersion")
  }
  if prefs.integer(forKey:"sda.mobileDirectVersion") < 1 {
   for (k,v) in [("sda.hrtfSet","dense"),("sda.wet",0.0),("sda.direct",true),("sda.directional",true),("sda.near",false),("sda.room","")] as [(String,Any)] { prefs.set(v,forKey:k) }
   prefs.set(1,forKey:"sda.mobileDirectVersion")
  }
  if prefs.integer(forKey:"sda.objectRenderingVersion") < 2 {
   prefs.set(true,forKey:"sda.direct"); prefs.set(true,forKey:"sda.directional")
   prefs.set(2,forKey:"sda.objectRenderingVersion")
  }
  return ["alacStereoUpmix":prefs.bool(forKey:"sda.alacStereoUpmix"), "systemSpatialStereo":prefs.bool(forKey:"sda.systemSpatialStereo"), "systemSpatial360RA":prefs.bool(forKey:"sda.systemSpatial360RA"), "systemSpatial360RAActive":systemSpatial != nil, "layout": layout, "hrtfSet": "dense",
   "hrtfWetWeight": 0.0, "spatialCueDb": spatialCueDb(),
   "listeningProfile": prefs.string(forKey:"sda.listeningProfile") ?? #"{"rear":1,"height":1,"bassDb":0,"trebleDb":0}"#,
   "spatialEnhancementEnabled": prefs.bool(forKey:"sda.spatialEnhancement"),
   "headTrackingEnabled": prefs.bool(forKey:"sda.headTracking"),
   "binauralEnabled": prefs.object(forKey:"sda.binauralEnabled") ?? true,
   "direct": prefs.object(forKey: "sda.direct") ?? true, "directional": prefs.object(forKey: "sda.directional") ?? true,
   "nearField": false, "metresPerUnit": prefs.object(forKey: "sda.scale") ?? 1.0,
   "roomId": savedRoom(), "volumeBalanceEnabled": prefs.bool(forKey: "sda.balance"), "appleLoudnessEnabled": prefs.bool(forKey:"sda.appleLoudness")]
 }
 private var activeHrtfManifest: String?
 func hrtfPath(_ set: String) throws -> String {
  if let path = activeHrtfManifest { return path }
  if let path = try PersonalHrtfStore.selectedPath() { activeHrtfManifest = path; return path }
  let directory = "hrtf-restored/hrtf-dense"
  let path = try assetRoot().appendingPathComponent(directory).appendingPathComponent("hrtf-set.json")
  guard FileManager.default.fileExists(atPath: path.path) else { throw SdaError.message("HRTF 测量资源缺失") }
  activeHrtfManifest = path.path
  return path.path
 }
 func stopNative(keepMotion: Bool = false) {
  if !keepMotion { stopHeadTracking() }
  generation += 1
  activeHrtfManifest = nil
  finishPreparation(); interruptionWasPlaying = false; sessionInterrupted = false; sessionActivationPending = false
  systemSpatial?.close(); systemSpatial = nil
  alacActive = false; alacUpmixActive = false; sdarActive = false
  indexedPlayback=false;activeInput=nil;pendingSeek=nil;feedAlive=false
  // Stop callbacks before freeing the C handle. Do not reset on preset changes.
  audio?.stop()
  if let node = source { audio?.detach(node) }
  audio = nil; source = nil
  if let h = handle { sda_ios_close(h); handle = nil }
  isPaused = false; done = false
  MPNowPlayingInfoCenter.default().playbackState = .stopped
  MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
 }
 // Serialized with the feeder; no decoder, clock, loudness or audio reset.
 func setAlacStereoUpmix(_ enabled: Bool) {
  prefs.set(enabled,forKey:"sda.alacStereoUpmix")
  guard alacActive, hasPlayback else { return }
  alacUpmixActive = enabled
  layout = enabled ? "7.1.4" : "2.0"
  systemSpatial?.setAlacUpmix(enabled)
 }
 func startNative(codec: String?) throws {
  let session = AVAudioSession.sharedInstance()
  try session.setCategory(.playback, mode: .default, options: [])
  try session.setPreferredSampleRate(48000)
  try session.setPreferredIOBufferDuration(0.01)
  let sessionReady = try activatePlaybackSession()
  let s = settings()
  var configuration: [String:Any] = ["sampleRate":48000,"outputChannels":2,"layout":layout,
   "objectRendering":(s["direct"] as? Bool ?? true),"binauralEnabled":s["binauralEnabled"]!,"directObjectHrtf":s["direct"]!,"directionalHrtf":s["directional"]!,"hrtfWetWeight":s["hrtfWetWeight"]!, "referenceMonitor":s["roomId"]!]
  // Bind the source before exposing the engine or starting an audio callback.
  if let codec { configuration["sourceCodec"]=codec }
  let config = try json(configuration)
  var error: UnsafeMutablePointer<CChar>?
  guard let h = sda_ios_create(config, try hrtfPath(s["hrtfSet"] as! String), &error) else {
   _ = try decodeReply(error); throw SdaError.message("引擎初始化失败")
  }
  handle = h
  prepareHeadTrackingForPlayback()
  do {
   // Bundled kernels already contain the approved -6 dB cues.
   if spatialCueDb() != -6 { try saveSpatialCueDb(spatialCueDb()) }
   outputWatchdog.reset()
   try buildNativeOutput(h, start:sessionReady)
   if !sessionReady { isPaused = true; finishPreparation() }
   _ = try command("near", ["enabled":s["nearField"]!,"scale":s["metresPerUnit"]!])
   _ = try command("appleLoudness", ["enabled":s["appleLoudnessEnabled"]!])
   _ = try command("balance", ["enabled":s["volumeBalanceEnabled"]!])
   _ = try command("volume", ["volume":1.0])
   _ = try command("spatialEnhancement", ["enabled":s["spatialEnhancementEnabled"]!])
   _ = try command("listeningProfile", ["json":s["listeningProfile"]!])
   if !sessionReady { _ = try command("pause", ["paused":true]) }
   hrtfState = "KU100 · 61 方向 · 历史兼容插值 · 前后/上下空间线索 · iOS 原生输出"
   let experiment = try assetRoot().appendingPathComponent("ios-experiment.json")
   if FileManager.default.fileExists(atPath: experiment.path) {
    let data = try Data(contentsOf: experiment)
    let info = (try JSONSerialization.jsonObject(with:data)) as? [String:Any]
    let count = info?["directionCount"] as? Int ?? 0
    hrtfState = count > 0 ? "\(info?["userFacingName"] as? String ?? "高解析空间渲染") · 实际方向定位 · 前后／上下空间线索" : hrtfState

   }
   if (try PersonalHrtfStore.selectedPath()) != nil {
    hrtfState = "SDA Spatial · 个人 HRTF · 原生渲染"
   }
  } catch { stopNative(); throw error }
 }
 // Replace only the Apple output graph. Keep the native decoder, FIFO,
 // pending object metadata and consumed-sample clock intact.
 func buildNativeOutput(_ h: UnsafeMutableRawPointer, start: Bool) throws {
  if let previous = audio {
   previous.stop()
   if let source { previous.detach(source) }
  }
  audio = nil; source = nil
  let engine = AVAudioEngine()
  let format = AVAudioFormat(standardFormatWithSampleRate:48000,channels:2)!
  let node = AVAudioSourceNode(format:format) { _, _, frames, list -> OSStatus in
   let buffers = UnsafeMutableAudioBufferListPointer(list)
   guard buffers.count == 2, let l = buffers[0].mData, let r = buffers[1].mData else { return kAudio_ParamError }
   sda_ios_render(h,l.assumingMemoryBound(to:Float.self),r.assumingMemoryBound(to:Float.self),Int(frames))
   return noErr
  }
  engine.attach(node); engine.connect(node,to:engine.mainMixerNode,format:format)
  audio = engine; source = node
  engine.prepare()
  if start { try engine.start() }
 }
 func setPaused(_ paused: Bool) throws -> Bool {
  guard hasPlayback, paused || !done else { return false }
  outputWatchdog.reset()
  if paused {
   sessionActivationPending = false
   finishPreparation()
   _ = try command("pause",["paused":true])
   // The worker command is asynchronous. Freeze the Apple consumer as well so
   // queued DSP work cannot advance the audible clock after pause returns.
   audio?.pause()
  } else {
   if failure != nil { throw SdaError.message("音频输出发生错误，请重新播放") }
   if systemSpatial?.started == false { beginPreparation(generation) }
   guard try activatePlaybackSession() else {
    _ = try command("pause", ["paused":true])
    audio?.pause(); isPaused = true; updateNowPlaying()
    return false
   }
   _ = try command("pause",["paused":false])
   if audio?.isRunning == false { try audio?.start() }
  }
  isPaused = paused
  if !allowsHeadTrackingNow { stopHeadTracking() } else { startHeadTracking() }
  updateNowPlaying(); return true
 }
 func updateNowPlaying() {
  guard hasPlayback else { return }
  let s = (try? command("status")) as? [String: Any] ?? [:]
  let endedPosition = done ? ((s["decodedSamplePos"] as? NSNumber)?.doubleValue ?? 0)/48 : nil
  var info = mediaInfo
  info.merge([MPMediaItemPropertyTitle:title,
   MPMediaItemPropertyPlaybackDuration:duration/1000,
   MPNowPlayingInfoPropertyElapsedPlaybackTime:(endedPosition ?? (s["positionMs"] as? Double ?? 0))/1000,
   MPNowPlayingInfoPropertyPlaybackRate:(isPaused || done || s["preparingAudio"] as? Bool == true) ? 0.0 : 1.0,
   MPNowPlayingInfoPropertyDefaultPlaybackRate:1.0,
   MPNowPlayingInfoPropertyIsLiveStream:false,
   MPNowPlayingInfoPropertyExternalContentIdentifier:trackHash,
   MPNowPlayingInfoPropertyMediaType:MPNowPlayingInfoMediaType.audio.rawValue]) { _, new in new }
  MPNowPlayingInfoCenter.default().nowPlayingInfo = info
  MPNowPlayingInfoCenter.default().playbackState = done ? .stopped : isPaused ? .paused : .playing
 }
 func setMediaMetadata(_ hash: String, _ metadata: [String:Any]) {
  guard hasPlayback, hash == trackHash, !sdarActive else { return }
  if let value = metadata["title"] as? String, !value.isEmpty { title = value }
  if let value = metadata["artist"] as? String { mediaInfo[MPMediaItemPropertyArtist] = value }
  if let value = metadata["album"] as? String { mediaInfo[MPMediaItemPropertyAlbumTitle] = value }
  if let value = metadata["albumArtist"] as? String { mediaInfo[MPMediaItemPropertyAlbumArtist] = value }
  if let value = metadata["durationMs"] as? Double, value.isFinite, value > 0 { duration = value }
  if let uri = metadata["coverUri"] as? String, uri.hasPrefix("data:image/"),
     let comma = uri.firstIndex(of:","), uri.count <= 16*1024*1024,
     let data = Data(base64Encoded:String(uri[uri.index(after:comma)...])), let image = UIImage(data:data) {
   mediaInfo[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize:image.size) { _ in image }
  }
  updateNowPlaying()
 }
 func beginPreparation(_ token: Int) {
  finishPreparation()
  let serial = preparationSerial
  preparationLease = PlaybackPreparationLease { [weak self] in
   guard let self else { return }
   self.locked {
    guard self.generation == token, self.preparationSerial == serial, self.preparationLease != nil else { return }
    self.recordPlaybackEvent("preparationExpired")
    self.stopNative(); self.failure = "后台音频准备时间已到，请回到前台重新播放"
   }
  }
 }
 func finishPreparation() { guard preparationLease != nil else { return }; preparationSerial += 1; preparationLease?.end(); preparationLease = nil }
 func recordPlaybackEvent(_ event: String, detail: String = "") {
  let status = hasPlayback ? (try? command("status")) as? [String:Any] ?? [:] : [:]
  playbackEvents.append(["time":Date().timeIntervalSince1970,"event":event,"detail":detail,
   "generation":generation,"background":inBackground,"paused":isPaused,"done":done,
   "sessionInterrupted":sessionInterrupted,"engineRunning":audio?.isRunning ?? false,
   "route":systemSpatial == nil ? "SDA-HRTFHQ" : "system714",
   "rendererRevision":status["rendererRevision"] ?? "unavailable",
   "spatialBalanceAlgorithm":status["spatialBalanceAlgorithm"] ?? "system-renderer",
   "liveLoudnessDucking":status["liveLoudnessDucking"] ?? false,
   "volumeBalance":status["volumeBalanceEnabled"] ?? false,
   "spatialBalance":status["spatialEnhancementEnabled"] ?? false,
   "binaural":status["binauralEnabled"] ?? false,
   "programmeGainDb":status["renderedProgramGainDb"] ?? 0,
   "rendererConfiguration":status["rendererConfiguration"] ?? [String:Any](),
   "decoded":status["decodedSamplePos"] ?? 0,"consumed":status["consumedSamplePos"] ?? 0])
  if playbackEvents.count > 96 { playbackEvents.removeFirst(playbackEvents.count-96) }
  let url = FileManager.default.urls(for:.cachesDirectory,in:.userDomainMask)[0].appendingPathComponent("sda-playback-diagnostics.json")
  if let text = try? json(playbackEvents) { try? Data(text.utf8).write(to:url,options:.atomic) }
 }
 func recoverOutputIfNeeded(_ reason: String, status: [String:Any]? = nil) throws {
  if sessionActivationPending && hasPlayback && !done && !sessionInterrupted {
   _ = try setPaused(false)
   return
  }
  guard hasPlayback, !isPaused, !done, !sessionInterrupted, !recoveringOutput else {
   outputWatchdog.reset(); return
  }
  recoveringOutput = true; defer { recoveringOutput = false }
  if let audio, let handle {
   let snapshot = try status ?? (command("status") as? [String:Any] ?? [:])
   let callbacks = (snapshot["outputCallbacks"] as? NSNumber)?.uint64Value ?? 0
   let stalled = outputWatchdog.stalled(now:ProcessInfo.processInfo.systemUptime,
    callbacks:callbacks,expectedRunning:audio.isRunning)
   if !audio.isRunning || stalled {
    guard try activatePlaybackSession() else {
     _ = try command("pause", ["paused":true]); audio.pause(); isPaused = true
     outputWatchdog.reset(); return
    }
    if stalled { try buildNativeOutput(handle,start:true) }
    else { try audio.start() }
    outputWatchdog.reset()
    recordPlaybackEvent(stalled ? "callbackStallRecovery" : "engineRestart",detail:reason)
   }
  }
  if let system = systemSpatial { try system.pump() }
  startHeadTracking()
 }
 func installSystemControls() {
  sda_ios_acceleration_foreground(UIApplication.shared.applicationState == .active)
  observers.append(NotificationCenter.default.addObserver(forName:UIApplication.willResignActiveNotification,object:nil,queue:nil) { _ in
   sda_ios_acceleration_foreground(false)
  })
  observers.append(NotificationCenter.default.addObserver(forName:ProcessInfo.thermalStateDidChangeNotification,object:nil,queue:nil) { [weak self] _ in
   guard let self else { return }
   self.locked { self.recordPlaybackEvent("thermalStateChanged",detail:String(ProcessInfo.processInfo.thermalState.rawValue)) }
  })
  observers.append(NotificationCenter.default.addObserver(forName:UIScreen.capturedDidChangeNotification,object:nil,queue:nil) { [weak self] _ in
   guard let self else { return }
   self.locked {
    self.recordPlaybackEvent("screenCaptureChanged")
    self.stopHeadTracking()
    do { try self.recoverOutputIfNeeded("screenCapture") } catch { self.recordPlaybackEvent("outputRecoveryError",detail:String(describing:error)) }
    self.startHeadTracking()
   }
  })
  for notification in [UIApplication.didEnterBackgroundNotification, UIApplication.didBecomeActiveNotification] {
   observers.append(NotificationCenter.default.addObserver(forName: notification, object:nil, queue:nil) { [weak self] _ in
    guard let self else { return }
    sda_ios_acceleration_foreground(notification == UIApplication.didBecomeActiveNotification)
    self.locked {
     self.inBackground = notification == UIApplication.didEnterBackgroundNotification
     if self.inBackground { self.backgroundTransitions += 1 }
     self.recordPlaybackEvent(self.inBackground ? "background" : "foreground")
     do { try self.recoverOutputIfNeeded("lifecycle") } catch { self.recordPlaybackEvent("outputRecoveryError",detail:String(describing:error)) }
     if !self.allowsHeadTrackingNow { self.stopHeadTracking() } else { self.startHeadTracking() }
     self.updateNowPlaying()
    }
   })
  }
  for notification in [UIApplication.protectedDataWillBecomeUnavailableNotification, UIApplication.protectedDataDidBecomeAvailableNotification] {
   observers.append(NotificationCenter.default.addObserver(forName:notification,object:nil,queue:nil) { [weak self] _ in
    guard let self else { return }; self.locked { self.recordPlaybackEvent("protectedData",detail:notification.rawValue) }
   })
  }
  observers.append(NotificationCenter.default.addObserver(forName:UIApplication.didReceiveMemoryWarningNotification,object:nil,queue:nil) { [weak self] _ in
   guard let self else { return }; self.locked { self.recordPlaybackEvent("memoryWarning") }
  })
  let center = MPRemoteCommandCenter.shared()
  remoteTargets.append((center.pauseCommand, center.pauseCommand.addTarget { [weak self] _ in
   guard let self else { return .commandFailed }; return self.locked { (try? self.setPaused(true)) == true ? .success : .commandFailed }
  }))
  remoteTargets.append((center.playCommand, center.playCommand.addTarget { [weak self] _ in
   guard let self else { return .commandFailed }; return self.locked { (try? self.setPaused(false)) == true ? .success : .commandFailed }
  }))
  remoteTargets.append((center.togglePlayPauseCommand, center.togglePlayPauseCommand.addTarget { [weak self] _ in
   guard let self else { return .commandFailed }; return self.locked { (try? self.setPaused(!self.isPaused)) == true ? .success : .commandFailed }
  }))
  observers.append(NotificationCenter.default.addObserver(forName: AVAudioSession.interruptionNotification, object:nil, queue:nil) { [weak self] note in
   guard let self, let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
         let type = AVAudioSession.InterruptionType(rawValue:raw) else { return }
   self.locked {
    self.recordPlaybackEvent("interruption",detail:String(describing:note.userInfo ?? [:]))
    if type == .began {
     let wasPending = self.sessionActivationPending
     self.sessionInterrupted = true; self.interruptionWasPlaying = self.hasPlayback && !self.isPaused
     _ = try? self.setPaused(true)
     self.interruptionWasPlaying = self.interruptionWasPlaying || wasPending
    } else {
     self.sessionInterrupted = false
     let shouldResume = self.interruptionWasPlaying && AVAudioSession.InterruptionOptions(rawValue:note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt ?? 0).contains(.shouldResume)
     self.interruptionWasPlaying = false
     if shouldResume { _ = try? self.setPaused(false) }
    }
   }
  })
  observers.append(NotificationCenter.default.addObserver(forName: AVAudioSession.routeChangeNotification, object:nil, queue:nil) { [weak self] note in
   guard let self else { return }
   self.locked {
    self.recordPlaybackEvent("routeChange",detail:String(describing:note.userInfo ?? [:]))
    self.stopHeadTracking()
    if (note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt) == AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue { _ = try? self.setPaused(true) }
    else { do { try self.recoverOutputIfNeeded("routeChange") } catch { self.failure = error.localizedDescription; self.recordPlaybackEvent("outputRecoveryError",detail:String(describing:error)) } }
    self.startHeadTracking()
   }
  })
  observers.append(NotificationCenter.default.addObserver(forName: .AVAudioEngineConfigurationChange, object:nil, queue:nil) { [weak self] _ in
   guard let self else { return }
   self.locked { do { try self.recoverOutputIfNeeded("configurationChange") } catch { self.failure = error.localizedDescription; self.recordPlaybackEvent("outputRecoveryError",detail:String(describing:error)) } }
  })
 }
 func play(_ uri: String, _ name: String, _ yaw: Double, _ hash: String) throws -> String {
  try locked {
   stopNative(keepMotion:!inBackground && prefs.bool(forKey:"sda.headTracking")); failure = nil; failureDiagnostic=[:]; compressedInputDiagnostic=[:]
   guard let url = URL(string:uri), url.isFileURL else { throw SdaError.message("请选择本地音频文件") }
   _ = settings() // Apply shared-renderer migration before selecting an output route.
   let ext = (name as NSString).pathExtension.lowercased()
   title=name;trackHash=hash;duration=0;mediaInfo=[MPNowPlayingInfoPropertyAssetURL:url]
   let input = try CompressedInput(url:url,name:name)
   alacActive = input.isAlac; sdarActive = input.isSdar
   alacUpmixActive = input.isAlac && prefs.bool(forKey:"sda.alacStereoUpmix")
   layout = input.isAlac ? (alacUpmixActive ? "7.1.4" : "2.0") : (ext == "mhas" ? "360RA-13" : "7.1.4")
   do {
    if !input.isSdar && (prefs.object(forKey:"sda.binauralEnabled") as? Bool ?? true) && (!input.isAv3a || input.av3aSpeakerBed) && ((["mhas", "av3a"].contains(ext) && prefs.bool(forKey:"sda.systemSpatial360RA")) || (input.isAlac && prefs.bool(forKey:"sda.systemSpatialStereo"))) {
     stopHeadTracking()
     let session = AVAudioSession.sharedInstance()
     try session.setCategory(.playback, mode:.default, options:[])
     try session.setPreferredSampleRate(48000)
     guard try activatePlaybackSession() else {
      throw SdaError.message("系统音频正被占用，请结束通话或其他音频后再播放")
     }
     systemSpatial = try SystemSpatial360(decodeReply:decodeReply,volume:1, alacUpmix:input.isAlac ? alacUpmixActive : nil, sourceCodec:input.isAv3a ? "av3a" : "mpegh")
     systemSpatial?.setAppleLoudness(prefs.bool(forKey:"sda.appleLoudness"))
     systemSpatial?.setBalance(prefs.bool(forKey:"sda.balance"))
     hrtfState = input.isAlac ? "ALAC 立体声 → \(alacUpmixActive ? "7.1.4 上混" : "2.0") · 苹果系统输出 · KU100/房间已旁路" : "\(input.isAv3a ? "Audio Vivid" : "360RA") → 7.1.4 · 苹果系统空间音频请求 · KU100/房间已旁路"
    } else { try startNative(codec:input.nativeCodec) }
    playbackYaw = prefs.bool(forKey:"sda.headTracking") || inBackground ? 0 : yaw
    title = name; trackHash = hash; mediaInfo = [MPNowPlayingInfoPropertyAssetURL:url]; duration = mediaDuration(url)
    // Compressed input is already bound by startNative; it never enters auto detection.
    if ext == "mp3" { _ = try command("mp3",["path":url.path]) }
    indexedPlayback=false
    if systemSpatial == nil, !input.isAlac, !input.isSdar, ext != "mp3" {
     let codec=ext == "mhas" ? "mpegh" : (input.nativeCodec ?? "eac3")
     if let info=(try? command("openIndexed",["path":url.path,"codec":codec])) as? [String:Any],info["seekable"] as? Bool == true { indexedPlayback=true;if let ms=info["durationMs"] as? NSNumber,ms.doubleValue>0 {duration=ms.doubleValue} }
     else if ext == "mhas" { _ = try command("mpegh") }
    }
    if input.isSdar {
     _ = try command("sdar",["path":url.path,"tempRoot":NSTemporaryDirectory()])
     let fileInfo = try command("sdarInfo") as? [String:Any] ?? [:]
     if let frames = fileInfo["frames"] as? NSNumber { duration=frames.doubleValue/48 }
     if let summary=fileInfo["summary"] as? [String:Any] {
      if let value=summary["title"] as? String, !value.isEmpty {title=value}
      if let value=summary["artist"] as? String {mediaInfo[MPMediaItemPropertyArtist]=value}
      if let value=summary["album"] as? String {mediaInfo[MPMediaItemPropertyAlbumTitle]=value}
      if let value=summary["albumArtist"] as? String {mediaInfo[MPMediaItemPropertyAlbumArtist]=value}
     }
     if let covers=fileInfo["covers"] as? [[String:Any]], let path=covers.first?["path"] as? String, let image=UIImage(contentsOfFile:path) {mediaInfo[MPMediaItemPropertyArtwork]=MPMediaItemArtwork(boundsSize:image.size){_ in image}}
     hrtfState="SDAR · 7.1.4 · 文件混音参数"
    }
    // Apply persisted balance after the new route/source is fully selected.
    _ = try command("balance",["enabled":prefs.bool(forKey:"sda.balance")])
    if !prefs.bool(forKey:"sda.headTracking") { _ = try command("yaw",["degrees":playbackYaw]) }
    startHeadTracking()
    // Every new playback derives its programme reference from this source.
    // Both descriptors must be opened before JS may unlink an extracted MHAS copy.
    let analysisInput: CompressedInput?
    if (systemSpatial?.requiresBalancePreanalysis == true || ext == "mhas") && !input.isAv3a && !input.isSdar { analysisInput = try CompressedInput(url:url,name:name) } else { analysisInput = nil }
    let token = generation
    if !sessionActivationPending { beginPreparation(token) }
    recordPlaybackEvent("play"); updateNowPlaying()
    activeInput=input;activeMp3=ext == "mp3";feedAlive=true
    feeder.async { [weak self] in self?.feed(input:input, mp3:ext == "mp3", token:token, hash:hash, analysisInput:analysisInput, stereoReferencePath:(!input.isSdar && (input.isAlac || ext == "mp3" || input.isAv3a)) ? url.path : nil) }
    return try json(["layout":layout,"authoredPlayback":input.isSdar])
   } catch { stopNative(); throw error }
  }
 }
 // Import normally supplies a complete route-specific reference. Older queue
 // entries perform one fallback pass and retain only the resulting scalars.
 func prepareSystemBalance(input: CompressedInput?, token: Int, hash: String) throws -> Bool {
  let identity=try input.map{try Programme360References.Identity($0.sourcePath)}
  let restored=locked { () -> Bool in
   guard generation==token,let system=systemSpatial,system.sourceCodec=="mpegh",!system.started,
    !system.measurementReady,let identity,let value=programme360References.value(hash,system:true,identity:identity) else{return false}
   do {try system.setMeasurement(value,decodeReply:decodeReply);return true}
   catch {programme360References.remove(hash,system:true);return false}
  }
  if restored{return true}
  let needed = locked { () -> Bool in
   guard generation == token, let system = systemSpatial,
     system.requiresBalancePreanalysis, (system.balanceEnabled || system.sourceCodec == "mpegh"), !system.started, !system.measurementReady else { return false }
   sda_ios_speakers_measure_only(system.decoder); return true
  }
  guard needed else { return locked { generation == token } }
  guard let analysis = input else { throw SdaError.message("360RA 响度分析输入未打开") }
  while true {
   guard locked({ generation == token && hasPlayback }) else { return false }
   let more: Bool? = try autoreleasepool {
    let data = try analysis.next(chunkBytes:1024)
    return try locked { () throws -> Bool? in
     guard generation == token, let system = systemSpatial else { return nil }
     if let data {
      _ = try system.decodeInput(data,finish:false,decodeReply:decodeReply); return true
     }
     _ = try system.decodeInput(nil,finish:true,decodeReply:decodeReply); return false
    }
   }
   guard let more else { return false }
   if !more { break }
  }
  return try locked {
   guard generation == token, let system = systemSpatial else { return false }
   let measurement = try json(decodeReply(sda_ios_speakers_measurement(system.decoder)))
   try system.restartAfterMeasurement(measurement,decodeReply:decodeReply)
   if system.sourceCodec=="mpegh",let identity,let input {
    guard try Programme360References.Identity(input.sourcePath)==identity else{throw SdaError.message("分析时音源发生变化，请重新打开文件")}
    programme360References.store(measurement,hash:hash,system:true,identity:identity)
   }
   return true
  }
 }
 // Older unprepared queue entries need one bounded first pass. Retain its
 // scalar result for subsequent plays; playback's reader remains untouched.
 func prepareNative360(input: CompressedInput?, token: Int, hash: String) throws -> Bool {
  guard let input else { throw SdaError.message("360RA 响度分析输入未打开") }
  let identity=try Programme360References.Identity(input.sourcePath)
  let restored=locked { () -> Bool in
   guard generation==token,systemSpatial==nil,let value=programme360References.value(hash,system:false,identity:identity) else{return false}
   do {_ = try command("mpeghNormalized",["json":value]);return true}
   catch {programme360References.remove(hash,system:false);return false}
  }
  if restored{return true}
  try locked {
   guard generation == token, systemSpatial == nil else { return }
   _ = try command("mpeghNormalizeBegin")
  }
  while true {
   guard locked({ generation == token && hasPlayback }) else { return false }
   let more: Bool? = try autoreleasepool {
    let data = try input.next(chunkBytes:24*1024)
    return try locked {
     guard generation == token, let h = handle else { return nil }
     guard let data else {
      let value=try json(command("mpeghNormalizeEnd"))
      guard try Programme360References.Identity(input.sourcePath)==identity else{throw SdaError.message("分析时音源发生变化，请重新打开文件")}
      programme360References.store(value,hash:hash,system:false,identity:identity)
      return false
     }
     _ = try data.withUnsafeBytes { try decodeReply(sda_ios_feed(h,$0.bindMemory(to:UInt8.self).baseAddress,data.count)) }
     return true
    }
   }
   guard let more else { return false }
   if !more { return true }
  }
 }
 private func prepare360Track(_ url:URL, hash:String) throws {
  let identity=try Programme360References.Identity(url.path)
  let system=locked{_ = settings();return prefs.bool(forKey:"sda.systemSpatial360RA") && (prefs.object(forKey:"sda.binauralEnabled") as? Bool ?? true)}
  if locked({programme360References.value(hash,system:system,identity:identity) != nil}){return}
  let importToken=locked{stereoImportGeneration}
  var error:UnsafeMutablePointer<CChar>?
  guard let reference=sda_ios_mpegh_reference_create(url.path,system,&error) else{
   _ = try decodeReply(error);throw SdaError.message("360RA 响度分析初始化失败")
  }
  defer{sda_ios_mpegh_reference_close(reference)}
  while locked({stereoImportGeneration==importToken}) {
   let completed:String?=try autoreleasepool {
    guard let step=try decodeReply(sda_ios_mpegh_reference_step(reference)) as? [String:Any] else{throw SdaError.message("360RA 响度分析结果无效")}
    guard step["done"] as? Bool == true else{return nil}
    guard let value=step[system ? "measurement" : "normalization"] as? [String:Any] else{throw SdaError.message("360RA 整曲响度参考缺失")}
    return try json(value)
   }
   if let completed {
    guard try Programme360References.Identity(url.path)==identity else{throw SdaError.message("分析时音源发生变化，请重新打开文件")}
    locked{if stereoImportGeneration==importToken{programme360References.store(completed,hash:hash,system:system,identity:identity)}}
    return
   }
  }
  throw SdaError.message("360RA 响度分析已取消")
 }
 // Scalar programme settings belong to loaded sources in this app session; never persist them.
 func prepareStereoTrack(_ uri: String, _ name: String, _ hash: String) throws {
  guard let url = URL(string:uri), url.isFileURL else { throw SdaError.message("请选择本地音频文件") }
  guard hash.range(of:"^[0-9a-f]{64}$",options:.regularExpression) != nil else { throw SdaError.message("文件标识无效") }
  let ext = (name as NSString).pathExtension.lowercased()
  guard ["mp3","m4a","mp4","av3a","mhas"].contains(ext) else { return }
  let input = try CompressedInput(url:url,name:name)
  if ext=="mhas",!input.isSdar {try withExtendedLifetime(input){try prepare360Track(url,hash:hash)};return}
  guard !input.isSdar && (input.isAlac || ext == "mp3" || input.isAv3a) else { return }
  let identity = try stereoSourceIdentity(url.path)
  if locked({ loadedProgrammeReferences[hash]?.0 == identity }) {
   recordReferencePreparation([:],elapsed:0,av3a:input.isAv3a,reused:true);return
  }
  let importToken = locked { stereoImportGeneration }
  guard let measurement = try measureNativeStereoReference(path:url.path,alac:input.isAlac,av3a:input.isAv3a,valid:{
   self.locked { self.stereoImportGeneration == importToken }
  }) else { throw SdaError.message("立体声分析已取消") }
  guard try stereoSourceIdentity(url.path) == identity else { throw SdaError.message("分析时音源发生变化，请重新打开文件") }
  locked { if stereoImportGeneration == importToken { loadedProgrammeReferences[hash] = (identity,measurement) } }
 }
 private func measureNativeStereoReference(path: String, alac: Bool, av3a: Bool, valid: () -> Bool) throws -> String? {
  guard valid() else { return nil }
  #if targetEnvironment(simulator)
  locked { ciProgrammeAnalyses += 1 }
  #endif
  let analysisStarted=ProcessInfo.processInfo.systemUptime
  var error: UnsafeMutablePointer<CChar>?
  var referenceHrtf=""
  if av3a { referenceHrtf=try hrtfPath("dense") }
  guard let reference = (av3a ? sda_ios_av3a_reference_create_with_hrtf(path, referenceHrtf, &error) : sda_ios_stereo_reference_create(path, alac, &error)) else {
   _ = try decodeReply(error); throw SdaError.message("立体声响度分析初始化失败")
  }
  defer { sda_ios_stereo_reference_close(reference) }
  while valid() {
   let completed: String? = try autoreleasepool {
    guard let step = try decodeReply(sda_ios_stereo_reference_step(reference)) as? [String:Any] else {
     throw SdaError.message("立体声响度分析结果无效")
    }
    if step["done"] as? Bool != true { return nil }
    guard let measurement = step["measurement"] as? [String:Any] else { throw SdaError.message("立体声整曲响度参考缺失") }
    recordReferencePreparation(step["diagnostics"] as? [String:Any] ?? [:],elapsed:ProcessInfo.processInfo.systemUptime-analysisStarted,av3a:av3a,reused:false)
    return try json(measurement)
   }
   if let completed { return completed }
  }
  return nil
 }
 func prepareNativeStereoReference(path: String?, alac: Bool, av3a: Bool, token: Int, hash: String) throws -> Bool {
  guard let path else { return locked { generation == token } }
  let identity = try stereoSourceIdentity(path)
  let valid = { self.locked { self.generation == token && self.hasPlayback && (self.systemSpatial == nil || av3a) } }
  guard valid() else { return false }
  let ready = locked { loadedProgrammeReferences[hash].flatMap { $0.0 == identity ? $0.1 : nil } }
  guard let measurement = try ready ?? measureNativeStereoReference(path:path,alac:alac,av3a:av3a,valid:valid) else { return false }
  guard try stereoSourceIdentity(path) == identity else { throw SdaError.message("分析时音源发生变化，请重新打开文件") }
  return try locked {
   guard generation == token && hasPlayback else { return false }
   loadedProgrammeReferences[hash] = (identity,measurement)
   if let system = systemSpatial {
    guard av3a else { return false }
    // AV3A's decoded speaker reference is shared with the Apple speaker route.
    // Install it even with balance off so a later toggle uses this same programme.
    try system.restartAfterMeasurement(measurement,decodeReply:decodeReply)
   } else { _ = try command("measured", ["json":measurement]) }
   return true
  }
 }
 func requestSeek(_ positionMs:Double, expectedHash:String) throws -> Bool {
  try locked {
   guard trackHash == expectedHash else { throw SdaError.message("歌曲已经切换，请重新定位") }
   guard hasPlayback, let input=activeInput,systemSpatial == nil else { throw SdaError.message("当前输出路径暂不支持快速定位") }
   guard positionMs.isFinite,positionMs >= 0, duration > 0 else { throw SdaError.message("定位时间无效") }
   guard input.isAlac || input.isSdar || activeMp3 || indexedPlayback else { throw SdaError.message("此文件缺少可用的定位索引") }
   pendingSeek=min(positionMs,max(0,duration-1));resumeAfterSeek=resumeAfterSeek || done
   // Stop old audio immediately; the feeder owns all decoder/reader mutation.
   _ = try command("pause",["paused":true])
   if !feedAlive {
    feedAlive=true;let token=generation;let hash=trackHash;let mp3=activeMp3
    feeder.async { [weak self] in self?.feed(input:input,mp3:mp3,token:token,hash:hash,analysisInput:nil) }
   }
   return true
  }
 }
 func feed(input: CompressedInput, mp3: Bool, token: Int, hash: String, analysisInput: CompressedInput?, stereoReferencePath: String? = nil) {
  defer { locked { if generation == token { feedAlive=false } } }
  var finished = false
  var endDrain = PlaybackEndDrain()
  var lastClock: UInt64 = 0
  var lastProgress = Date()
  var lastInfo = Date.distantPast
  do {
   let systemMode = locked { systemSpatial != nil && generation == token }
   if systemMode && !input.isAv3a { if !(try prepareSystemBalance(input:analysisInput,token:token,hash:hash)) { return }; lastProgress = Date() }
   else if !systemMode && analysisInput != nil {
    if !(try prepareNative360(input:analysisInput,token:token,hash:hash)) { return }; lastProgress = Date()
   }
   else { if !(try prepareNativeStereoReference(path:stereoReferencePath,alac:input.isAlac,av3a:input.isAv3a,token:token,hash:hash)) { return }; lastProgress = Date() }
   while true {
    // A long-lived GCD loop must drain Cocoa temporaries per iteration.
    let keepFeeding = try autoreleasepool { () throws -> Bool in
    let shouldWait: Bool? = try locked {
     guard generation == token, hasPlayback else { return nil }
     if let target=pendingSeek {
      pendingSeek=nil
      if input.isAlac { let origin=try input.seekPCM(positionMs:target);_ = try command("seek",["positionMs":target,"originSample":origin]) }
      else { _ = try command("seek",["positionMs":target]) }
      finished=false;done=false;failure=nil;endDrain.reset();lastClock=UInt64(target*48);lastProgress=Date()
      if resumeAfterSeek { isPaused=false };resumeAfterSeek=false
      _ = try setPaused(isPaused)
      recordPlaybackEvent("seek",detail:"indexed-live-renderer")
     }
     if isPaused {
      endDrain.reset()
      lastProgress = Date()
      // Finish the existing bounded startup preroll while paused. Keep the
      // synchronizer stopped; resume can then submit already decoded PCM.
      if systemSpatial?.needsStartupWork != true { return true }
     }
     let status = try command("status") as! [String:Any]
     try recoverOutputIfNeeded("decode",status:status)
     let decoded = (status["decodedSamplePos"] as? NSNumber)?.uint64Value ?? 0
     let consumed = (status["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
     if consumed > 0 { finishPreparation() }
     if consumed != lastClock { lastClock = consumed; lastProgress = Date() }
     if decoded > 0 && status["preparingAudio"] as? Bool != true && Date().timeIntervalSince(lastProgress) > 15 { throw SdaError.message("iOS 音频输出停止消耗数据: decoded=\(decoded), consumed=\(consumed), callbacks=\(status["outputCallbacks"] ?? 0), fifo=\(status["fifoFrames"] ?? 0), engineRunning=\(audio?.isRunning == true), system=\(systemMode)") }
     if Date().timeIntervalSince(lastInfo) > 1 {
      // Advance metadata even while React polling is suspended. Keep future
      // events, coalesce consumed events to the current object snapshot.
      _ = try command("objects"); updateNowPlaying(); lastInfo = Date()
     }
     if finished {
      // The native clock counts samples handed to AVAudioEngine. Its device
      // may still hold the final buffers (especially Bluetooth/AirPlay).
      let session=AVAudioSession.sharedInstance()
      let latency=systemMode ? 0 : max(source?.outputPresentationLatency ?? 0,session.outputLatency)+session.ioBufferDuration
      if endDrain.ready(inputFinished:true,decoded:decoded,consumed:consumed,
          fifoFrames:status["fifoFrames"] as? Int ?? 0,pendingBatches:status["pendingBatches"] as? Int ?? 0,
          now:ProcessInfo.processInfo.systemUptime,outputLatency:latency) {
       if try advanceNativeQueue() { return nil }
       done = true
       _ = try setPaused(true)
       recordPlaybackEvent("ended"); updateNowPlaying(); return nil
      }
      return true
     }
     if status["preparingAudio"] as? Bool == true { return false }
     // Bound ALAC lookahead so a live switch does not sit behind four seconds.
     // Before the first output frame, decoder coverage must exceed the iOS
     // rendered startup reserve (32768 frames) plus convolution latency.
     // Restore the small ALAC live-switch lead once the consumer advances.
     let lead = consumed == 0 ? 4*48000 : (alacActive ? 24000 : 4*48000)
     return decoded > consumed + UInt64(lead) || (status["fifoFrames"] as? Int ?? 0) > lead
    }
    guard let wait = shouldWait else { return false }
    if wait { Thread.sleep(forTimeInterval:0.02); return true }
    if systemMode && locked({systemSpatial?.preparingAudio == true}) {
     if !(try prepareSystemBalance(input:analysisInput,token:token,hash:hash)) { return false }; lastProgress = Date()
    }
    let previousRecoveries=input.indexedRecoveryCount
    let data = (mp3 || input.isSdar || indexedPlayback) ? nil : try input.next(chunkBytes:systemMode ? 1024 : 24*1024)
    try locked {
     guard generation == token, hasPlayback else { return }
     compressedInputDiagnostic=input.diagnosticState
     if input.indexedRecoveryCount > previousRecoveries { lastProgress=Date(); recordPlaybackEvent("compressedReaderRecovered",detail:"verified-indexed-mp4") }
     var eof = false
     if indexedPlayback { let result=try command("pullIndexed") as! [String:Any];eof=result["eof"] as? Bool == true }
     else if mp3 { let result = try command("pullMp3") as! [String:Any]; eof = result["eof"] as? Bool == true }
     else if input.isSdar { let result=try command("pullSdar") as! [String:Any]; eof=result["eof"] as? Bool == true }
     else if let data, let system = systemSpatial { try system.feed(data,finish:false,decodeReply:decodeReply) }
     else if let data, input.isAlac, let h = handle {
      _ = try data.withUnsafeBytes { try decodeReply(sda_ios_alac_feed(h,$0.bindMemory(to:UInt8.self).baseAddress,data.count,alacUpmixActive)) }
     }
     else if let data, let h = handle { let result = try data.withUnsafeBytes { try decodeReply(sda_ios_feed(h, $0.bindMemory(to: UInt8.self).baseAddress, data.count)) } as? [String:Any]; if let errors = result?["errors"] as? [String], !errors.isEmpty { throw SdaError.message(errors.joined(separator:"; ")) } }
     else { eof = true }
     if eof {
      let result = try command("finish") as? [String:Any]
      if let errors = result?["errors"] as? [String], !errors.isEmpty { throw SdaError.message(errors.joined(separator:"; ")) }
      let finalStatus = try command("status") as! [String:Any]
      guard let samples = finalStatus["decodedSamplePos"] as? NSNumber, samples.doubleValue > 0 else {
       throw SdaError.message("已读完音轨，但没有解码出任何音频")
      }
      duration = samples.doubleValue / 48
      finished = true
     }
    }
    return true
    }
    if !keepFeeding { return }
   }
  } catch { locked { if generation == token { finishPreparation(); done = true; failure = error.localizedDescription; failureDiagnostic=Self.safePlaybackFailure(error); compressedInputDiagnostic=input.diagnosticState; recordPlaybackEvent("feedError",detail:String(describing:error)); _ = try? setPaused(true) } } }
 }
 // Called only by the serialized native feeder under the player lock, before
 // stopping the old consumer. No React timer/import/bridge round trip at EOF.
 func advanceNativeQueue() throws -> Bool {
  guard let index = playbackQueue.firstIndex(where: { $0["hash"] as? String == trackHash }) else { return false }
  let next = playbackMode == "repeat-one" ? index : index + 1
  guard next < playbackQueue.count || playbackMode == "repeat-all" else { return false }
  let track = playbackQueue[next % playbackQueue.count]
  guard let uri = track["uri"] as? String, let name = track["name"] as? String,
   let hash = track["hash"] as? String else { return false }
  let lease = PlaybackPreparationLease(expired: {})
  defer { lease.end() }
  do {
   _ = try play(uri,name,playbackYaw,hash)
   setMediaMetadata(hash,track["metadata"] as? [String:Any] ?? [:])
   recordPlaybackEvent("nativeQueueAdvance",detail:hash)
  } catch {
   // play() changes generation even on failure; the outgoing feeder must not
   // swallow this error through its stale-generation catch guard.
   stopNative(); done = true; failure = error.localizedDescription;failureDiagnostic=Self.safePlaybackFailure(error)
   recordPlaybackEvent("nativeQueueError",detail:failure ?? "")
  }
  return true
 }
 func mediaDuration(_ url: URL) -> Double { let seconds = CMTimeGetSeconds(AVURLAsset(url:url).duration); return seconds.isFinite ? max(0,seconds*1000) : 0 }
 // Fixed coefficients are built into the native library, not unpacked song data.
 func roomCatalog() throws -> [[String:Any]] { [] }
 func savedRoom() -> String { "" }
 func roomPath(_ id: String) throws -> String {
  guard id.isEmpty || id == "genelec-8351b" else { throw SdaError.message("未知参考监听室") }
  return id
 }
 func saveRoom(_ id: String) throws { try selectReferenceRoom(id) }
 func selectRenderingPreset(_ id: String) throws {
  let data = try Data(contentsOf:assetRoot().appendingPathComponent("rendering-presets.json"))
  let presets = try JSONSerialization.jsonObject(with:data) as? [[String:Any]] ?? []
  guard let p = presets.first(where:{$0["id"] as? String == id}),
   p["hrtfSet"] as? String == "dense",p["direct"] as? Bool == true,p["directional"] as? Bool == true,
   p["nearField"] as? Bool == false, let room = p["roomId"] as? String
   else { throw SdaError.message("未知空间渲染预设") }
  try selectReferenceRoom(room)
 }
 func selectReferenceRoom(_ id: String) throws {
  guard id.isEmpty else { throw SdaError.message("使用 SDA Spatial 统一渲染") }
  let snapshot: (Int,String,String,Int,Float)? = try locked {
   renderingSelectionEpoch += 1
   guard handle != nil && systemSpatial == nil else { saveReferencePreferences(id); return nil }
   return (generation,layout,try hrtfPath("dense"),renderingSelectionEpoch,Float(pow(10,spatialCueDb()/20)))
  }
  guard let snapshot else { return }
  var error: UnsafeMutablePointer<CChar>?
  guard let prepared = sda_ios_prepare_reference(snapshot.2,snapshot.1,id,snapshot.4,&error) else {
   _ = try decodeReply(error);throw SdaError.message("参考监听室准备失败")
  }
  defer { sda_ios_free_cues(prepared) }
  try locked {
   guard generation == snapshot.0,layout == snapshot.1,renderingSelectionEpoch == snapshot.3,
    let h = handle,systemSpatial == nil else { throw SdaError.message("播放或渲染设置已切换，请重新选择预设") }
   _ = try decodeReply(sda_ios_apply_cues(h,prepared))
   saveReferencePreferences(id)
   hrtfState = "SDA Spatial · 实际方向定位"
  }
 }
 private func saveReferencePreferences(_ id:String) {
  for (k,v) in [("sda.hrtfSet","dense"),("sda.wet",0.0),("sda.direct",true),("sda.directional",true),("sda.near",false),("sda.room",id)] as [(String,Any)] {prefs.set(v,forKey:k)}
 }

 /// Only enabled by the explicit simulator CI environment; never on ordinary launch.
 #if targetEnvironment(simulator)
 func runCISmoke() {
  var report: [String: Any] = ["ok": false]
  report["coldQueueEmpty"]=locked {playbackQueue.isEmpty && trackHash.isEmpty}
  report["legacyQueueRetired"] = !FileManager.default.fileExists(atPath:PlaybackStorage.queueFile.path)
  let savedBalance = prefs.bool(forKey:"sda.balance")
  let savedSystemPreference = prefs.bool(forKey:"sda.systemSpatial360RA")
  prefs.set(false,forKey:"sda.systemSpatial360RA")
  defer { prefs.set(savedSystemPreference,forKey:"sda.systemSpatial360RA"); prefs.set(savedBalance,forKey:"sda.balance") }
  do {
   let uri = try assetRoot().appendingPathComponent("ci-stereo-tones.m4a").absoluteString
   _ = try play(uri, "ci-stereo-tones.m4a", 0, "ci-generated-tone")
   let deadline = Date().addingTimeInterval(30)
   var changed = false
   while Date() < deadline {
    let complete = try locked { () throws -> Bool in
     if let failure { throw SdaError.message(failure) }
     let s = try command("status") as! [String: Any]
     let clock = (s["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
     if !changed && clock >= 4096 && !done {
      let token = generation
      prefs.set(true,forKey:"sda.systemSpatial360RA")
      guard systemSpatial == nil else { throw SdaError.message("开关打断现有 SDA 播放") }
      report["togglePreservesCurrentRoute"] = true
      _ = try command("preset", ["path":try hrtfPath("dense"),"wet":0.0,"direct":true,"directional":true])
      let after = try command("status") as! [String: Any]
      let afterClock = (after["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
      guard generation == token, afterClock >= clock else { throw SdaError.message("预设切换重置播放时钟") }
      report["presetClockBefore"] = clock
      report["presetClockAfter"] = after["consumedSamplePos"]
      _ = try setPaused(true)
      changed = true
     }
     if done {
      guard changed && clock >= 46080 else { throw SdaError.message("压缩音轨未完成实际播放") }
      report["ok"] = true; report["status"] = s
      report["hardwareSampleRate"] = AVAudioSession.sharedInstance().sampleRate
      return true
     }
     return false
    }
    if complete { break }
    if locked({isPaused && !done}) {
     Thread.sleep(forTimeInterval: 0.15)
     let before = try locked { try command("status") as! [String: Any] }
     Thread.sleep(forTimeInterval: 0.15)
     try locked {
      let after = try command("status") as! [String: Any]
      guard before["consumedSamplePos"] as? NSNumber == after["consumedSamplePos"] as? NSNumber else { throw SdaError.message("暂停仍消耗音频") }
      report["pauseClockStable"] = true
      _ = try setPaused(false)
     }
    }
    Thread.sleep(forTimeInterval: 0.02)
   }
   if report["ok"] as? Bool != true { throw SdaError.message("模拟器音频冒烟测试超时") }
   report["compressedReaderRecovery"] = try smokeReaderRecovery()
   let privateError=NSError(domain:AVFoundationErrorDomain,code:-11880,userInfo:[NSLocalizedDescriptionKey:"/private/test-user/song-secret.m4a",NSUnderlyingErrorKey:NSError(domain:NSOSStatusErrorDomain,code:-12551)])
   let safe=Self.safePlaybackFailure(privateError);let safeJSON=try json(safe)
   guard safe["category"] as? String == "invalid-sample-cursor", !safeJSON.contains("song-secret"), !safeJSON.contains("/private/") else { throw SdaError.message("远程诊断暴露私有路径或缺少错误分类") }
   report["diagnosticErrorPrivacyVerified"]=true

   report["native360RA"] = try smokeNative360()
   report["av3aQueue"] = try smokePreparedAv3aQueue()
   prefs.set(true,forKey:"sda.systemSpatial360RA")
   report["system360RA"] = try smokeSystem360()
   report["system360RAReopened"] = try smokeSystem360()
   prefs.set(true,forKey:"sda.balance")
   report["native360RAAfterSystem"] = try smokeNative360()
   locked { stopNative() }
   if #available(iOS 26.0, *) {
    let output = FileManager.default.urls(for:.documentDirectory,in:.userDomainMask).first!
    report["phase360RA"] = try Phase360Prototype.run(try assetRoot().appendingPathComponent("ci-360ra.mhas"),output:output,decodeReply:decodeReply)
   } else { throw SdaError.message("PHASE 原型需要 iOS 26 模拟器") }
  } catch { report["ok"] = false; report["error"] = error.localizedDescription }
  locked { stopNative() }
  if let dir = FileManager.default.urls(for:.documentDirectory,in:.userDomainMask).first,
     let data = try? JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys]) {
   try? data.write(to:dir.appendingPathComponent("sda-ci-smoke.json"),options:.atomic)
  }
 }

 func smokeReaderRecovery() throws -> [String:Any] {
  let url = try assetRoot().appendingPathComponent("ci-stereo-tones.m4a")
  let baseline = try CompressedInput(url:url,name:"ci-stereo-tones.m4a")
  var expected = Data()
  while let packet = try baseline.next() { expected.append(packet) }
  let resumed = try CompressedInput(url:url,name:"ci-stereo-tones.m4a")
  var actual = Data()
  // AVFoundation can batch many packets into one sample buffer. Reading to
  // EOF first would already adopt the verified index and make reopen a no-op.
  if let packet = try resumed.next() { actual.append(packet) }
  guard resumed.diagnosticState["backend"] as? String == "avassetreader" else { throw SdaError.message("恢复测试未进入 Apple 压缩读取路径") }
  try resumed.reopenAfterInterruption()
  while let packet = try resumed.next() { actual.append(packet) }
  guard actual == expected, !actual.isEmpty else { throw SdaError.message("压缩音轨恢复丢包或重复") }
  let indexed=try CompressedInput(url:url,name:"ci-stereo-tones.m4a")
  var recovered=Data()
  if let packet=try indexed.next() { recovered.append(packet) }
  guard indexed.diagnosticState["backend"] as? String == "avassetreader" else { throw SdaError.message("索引恢复测试已提前切换后端") }
  guard try indexed.recoverInvalidSampleCursor() else { throw SdaError.message("索引恢复不可用") }
  while let packet=try indexed.next() { recovered.append(packet) }
  guard recovered == expected else { throw SdaError.message("索引恢复丢包或重复") }
  return ["ok":true,"bytes":actual.count,"byteIdentical":true,"indexedByteIdentical":true]

 }

 // Use the real default KU100 route and sda.ios.decode dispatch queue.
 func smokeNative360() throws -> [String:Any] {
  prefs.set(false,forKey:"sda.systemSpatial360RA")
  let uri = try assetRoot().appendingPathComponent("ci-360ra.mhas").absoluteString
  _ = try play(uri,"ci-360ra.mhas",0,"ci-native-360ra")
  guard layout == "360RA-13" else { throw SdaError.message("360RA 源布局缺失") }
  let deadline = Date().addingTimeInterval(30)
  var displayedObjects = 0
  var requestedSeek=false,seekVerified=false
  while Date() < deadline {
   let complete: [String:Any]? = try locked {
    if let failure { throw SdaError.message(failure) }
    guard handle != nil, systemSpatial == nil else { throw SdaError.message("360RA 默认 KU100 路由缺失") }
    let status = try command("status") as! [String:Any]
    let objects=(try command("objects") as? [String:Any])?.count ?? 0
    displayedObjects = max(displayedObjects,objects)
    let clock=(status["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
    if !requestedSeek && clock>=12000 && !done {
     _ = try requestSeek(700,expectedHash:"ci-native-360ra");requestedSeek=true;return nil
    }
    if requestedSeek && clock>700*48+4096 && !done && objects==2 && !(status["soundingObjectIds"] as? [Int] ?? []).isEmpty {seekVerified=true}
    if done {
     let decoded = (status["decodedSamplePos"] as? NSNumber)?.uint64Value ?? 0
     let consumed = (status["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
     guard isPaused, audio?.isRunning == false,
       MPNowPlayingInfoCenter.default().playbackState == .stopped,
       MPNowPlayingInfoCenter.default().nowPlayingInfo?[MPNowPlayingInfoPropertyPlaybackRate] as? Double == 0 else { throw SdaError.message("KU100 ended output/media state is still active") }
     guard seekVerified, displayedObjects == 2, decoded > 48000, consumed >= decoded else { throw SdaError.message("360RA KU100 未完成播放") }
     guard status["volumeBalanceEnabled"] as? Bool == prefs.bool(forKey:"sda.balance"),
       status["volumeBalanceEligible"] as? Bool == true else { throw SdaError.message("KU100 音量平衡偏好未恢复") }
     let manifestURL = try assetRoot().appendingPathComponent("hrtf-restored/hrtf-dense/hrtf-set.json")
     let manifest = try JSONSerialization.jsonObject(with:Data(contentsOf:manifestURL)) as? [String:Any]
     let processing = manifest?["processing"] as? [String:Any]
     let expectedCues = (processing?["spatialCues"] as? Bool == true) || (manifest?["sharedDepthVersion"] as? Int == 1)
     guard status["spatialCuesEnabled"] as? Bool == expectedCues,
       status["roomEnabled"] as? Bool == false,
       status["nearFieldEnabled"] as? Bool == false,
       status["directObjectHrtf"] as? Bool == true,
       status["directionalHrtf"] as? Bool == true else { throw SdaError.message("共享 HRTF 策略或逐对象实际方向未生效") }
     return ["ok":true,"status":status,"route":"KU100","decodeQueue":"sda.ios.decode","displayedObjects":displayedObjects,"seekWithoutPauseVerified":seekVerified]
    }
    return nil
   }
   if let complete { return complete }
   Thread.sleep(forTimeInterval:0.01)
  }
  throw SdaError.message("360RA KU100 冒烟测试超时")
 }

 // Simulator-only real native queue regression with generated/public fixtures.
 func smokePreparedAv3aQueue() throws -> [String:Any] {
  let documents=FileManager.default.urls(for:.documentDirectory,in:.userDomainMask)[0]
  let url=documents.appendingPathComponent("sda-ci-generated-vivid.av3a")
  let fixture=try Data(contentsOf:assetRoot().appendingPathComponent("ci-vivid.av3a"))
  var bytes=Data();for _ in 0..<96 {bytes.append(fixture)};try bytes.write(to:url,options:.atomic)
  let hash=String(repeating:"a",count:64),first=String(repeating:"b",count:64),last=String(repeating:"c",count:64)
  let tone=try assetRoot().appendingPathComponent("ci-stereo-tones.m4a").absoluteString
  let motion=try assetRoot().appendingPathComponent("ci-360ra.mhas").absoluteString
  defer {locked{playbackQueue=[];playbackMode="sequence";stopNative();loadedProgrammeReferences.removeValue(forKey:hash)};try? FileManager.default.removeItem(at:url)}
  prefs.set(false,forKey:"sda.systemSpatial360RA");prefs.set(true,forKey:"sda.balance")
  let analysisStart=Date();try prepareStereoTrack(url.absoluteString,"ci-vivid.av3a",hash)
  let analyses=locked{ciProgrammeAnalyses};let preparationSeconds=Date().timeIntervalSince(analysisStart)
  locked{playbackQueue=[["hash":first,"uri":tone,"name":"ci-stereo-tones.m4a"],["hash":hash,"uri":url.absoluteString,"name":"ci-vivid.av3a"],["hash":last,"uri":motion,"name":"ci-360ra.mhas"]];playbackMode="sequence"}
  _ = try play(tone,"ci-stereo-tones.m4a",0,first)
  let deadline=Date().addingTimeInterval(35);var entered=false,seeked=false,away=false,back=false,repeatVerified=false
  var selectedGain:Double?,repeatGeneration:Int?
  while Date()<deadline {
   let complete=try locked { () throws -> Bool in
    if let failure {throw SdaError.message(failure)}
    guard hasPlayback else{return false}
    let status=try command("status") as! [String:Any]
    let clock=(status["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0
    if trackHash==hash && clock>12000 {
     guard ciProgrammeAnalyses==analyses else {throw SdaError.message("Vivid queue switch repeated whole analysis")}
     guard status["sourceCodec"] as? String=="av3a",status["rendererProgramEnabled"] as? Bool==true,
      let gain=status["programGainDb"] as? Double,gain.isFinite,gain<=0 else {throw SdaError.message("Vivid queue programme gain is invalid")}
     if let selectedGain {guard abs(gain-selectedGain)<0.0001 else{throw SdaError.message("Vivid gain drifted across seek/reopen")}}else{selectedGain=gain}
     entered=true
     if !seeked {_ = try requestSeek(3500,expectedHash:hash);seeked=true;return false}
     if back && repeatGeneration==nil {playbackQueue=[["hash":hash,"uri":url.absoluteString,"name":"ci-vivid.av3a"]];playbackMode="repeat-one";repeatGeneration=generation;_ = try requestSeek(max(0,duration-800),expectedHash:hash);return false}
     if let previous=repeatGeneration,generation>previous {repeatVerified=true;return true}
    }
    if entered && trackHash==last && clock>4096 && !back {away=true;_ = try play(url.absoluteString,"ci-vivid.av3a",0,hash);back=true}
    return false
   }
   if complete {break};Thread.sleep(forTimeInterval:0.01)
  }
  guard entered && seeked && away && back && repeatVerified else {throw SdaError.message("Vivid native queue regression timed out")}
  return ["ok":true,"enteredVivid":entered,"seekGainStable":seeked,"advancedAway":away,"reopenedWithoutAnalysis":back,"nativeRepeatOneVerified":repeatVerified,"analysisRuns":analyses,"preparationSeconds":preparationSeconds,"gainDb":selectedGain ?? 0]
 }

 func runCIBackgroundSmoke(_ mode: String) {
  let directory = FileManager.default.urls(for:.documentDirectory,in:.userDomainMask)[0]
  let reportURL = directory.appendingPathComponent("sda-ci-background.json")
  let readyURL = directory.appendingPathComponent("sda-ci-background-ready.json")
  let clip = directory.appendingPathComponent("ci-background.mhas")
  var report: [String:Any] = ["ok":false,"mode":mode,"physicalLockVerified":false]
  let oldSystem = prefs.bool(forKey:"sda.systemSpatial360RA"), oldBalance = prefs.bool(forKey:"sda.balance")
  defer {
   locked { playbackQueue = []; playbackMode = "sequence"; stopNative() }
   prefs.set(oldSystem,forKey:"sda.systemSpatial360RA"); prefs.set(oldBalance,forKey:"sda.balance")
   try? FileManager.default.removeItem(at:clip)
   if let text = try? json(report) { try? Data(text.utf8).write(to:reportURL,options:.atomic) }
  }
  do {
   let fixture = try Data(contentsOf:assetRoot().appendingPathComponent("ci-360ra.mhas"))
   var repeated = Data(); for _ in 0..<12 { repeated.append(fixture) }
   try repeated.write(to:clip)
   try FileManager.default.setAttributes([.protectionKey:FileProtectionType.complete],ofItemAtPath:clip.path)
   let beforeValue = try FileManager.default.attributesOfItem(atPath:clip.path)[.protectionKey]
   let beforeProtection = (beforeValue as? FileProtectionType) ?? (beforeValue as? String).map { FileProtectionType(rawValue:$0) }
   // CoreSimulator can accept setAttributes without implementing data protection.
   // Verify the policy separately, never report physical protection as proven.
   guard CompressedInput.lockedPlaybackProtection(.complete) == .completeUntilFirstUserAuthentication,
     CompressedInput.lockedPlaybackProtection(.completeUnlessOpen) == .completeUntilFirstUserAuthentication,
     CompressedInput.lockedPlaybackProtection(FileProtectionType.none) == FileProtectionType.none,
     CompressedInput.lockedPlaybackProtection(.completeUntilFirstUserAuthentication) == .completeUntilFirstUserAuthentication else {
    throw SdaError.message("锁屏副本保护策略不正确")
   }
   prefs.set(mode == "system",forKey:"sda.systemSpatial360RA"); prefs.set(mode == "system",forKey:"sda.balance")
   prefs.removeObject(forKey:"sda.loudness.system714.v1.ci-background-"+mode)
   _ = try play(clip.absoluteString,"ci-background.mhas",0,"ci-background-"+mode)
   let value = try FileManager.default.attributesOfItem(atPath:clip.path)[.protectionKey]
   let protection = (value as? FileProtectionType) ?? (value as? String).map { FileProtectionType(rawValue:$0) }
   let protectionAvailable = beforeProtection == .complete
   let protectionVerified = protectionAvailable && protection == .completeUntilFirstUserAuthentication
   #if targetEnvironment(simulator)
   if protectionAvailable && !protectionVerified { throw SdaError.message("导入副本未调整为锁屏可读保护级别") }
   #else
   guard protectionVerified else { throw SdaError.message("导入副本未调整为锁屏可读保护级别") }
   #endif
   // Mirrors JS discarding an extracted MHAS after playUri returns: both open
   // descriptors must remain valid for playback and the independent full scan.
   try FileManager.default.removeItem(at:clip)
   let startTransitions = locked { backgroundTransitions }
   let deadline = Date().addingTimeInterval(60)
   var ready = false
   var backgroundClock: UInt64?
   var sustainedBackground = false
   var sustainedEnd: UInt64 = 0
   var nextGeneration: Int?
   while Date() < deadline {
    let state: (UInt64, Bool, Bool) = try locked {
     if let failure { throw SdaError.message(failure) }
     let status = try command("status") as! [String:Any]
     return ((status["consumedSamplePos"] as? NSNumber)?.uint64Value ?? 0, inBackground && backgroundTransitions > startTransitions, preparationLease == nil)
    }
    if !ready && state.0 > 12000 && state.2 {
     ready = true
     try Data("{\"ready\":true}".utf8).write(to:readyURL,options:.atomic)
    }
    if state.1 && backgroundClock == nil { backgroundClock = state.0 }
    if let clock = backgroundClock, state.1, !sustainedBackground, state.0 > clock + 8*48000 {
     sustainedBackground = true
     sustainedEnd = state.0
     let nextURI = try assetRoot().appendingPathComponent("ci-360ra.mhas").absoluteString
     locked {
      playbackQueue = [["hash":trackHash,"uri":clip.absoluteString,"name":"ci-background.mhas"],
       ["hash":"ci-background-next-"+mode,"uri":nextURI,"name":"ci-360ra.mhas"]]
      playbackMode = "sequence"
     }
    }
    if sustainedBackground && state.1 {
     let progress = locked { () -> (Bool, Int) in
      let next = trackHash == "ci-background-next-"+mode
      if next { playbackMode = "repeat-one" }
      return (next,generation)
     }
     if progress.0 && nextGeneration == nil { nextGeneration = progress.1 }
     if let first = nextGeneration, progress.0, progress.1 > first, state.0 > 12000, state.2 {
     report = ["ok":true,"mode":mode,"backgroundNotificationObserved":true,
      "backgroundStart":backgroundClock ?? 0,"backgroundEnd":sustainedEnd,"preparationAssertionReleased":state.2,
      "nativeNextTrackVerified":true,"nativeRepeatOneVerified":true,"javascriptHandoffRequired":false,
      "ownedCopyProtectionVerified":protectionVerified,"ownedCopyProtectionPolicyVerified":true,
      "simulatorFileProtectionAvailable":protectionAvailable,"unlinkedAnalysisInputVerified":true,"physicalLockVerified":false,
      "events":locked { playbackEvents }]
     return
     }
    }
    Thread.sleep(forTimeInterval:0.02)
   }
   throw SdaError.message("真实后台播放未持续推进音频时钟")
  } catch { report["error"] = String(describing:error); report["events"] = locked { playbackEvents } }
 }

 func smokeSystem360() throws -> [String:Any] {
  prefs.set(true,forKey:"sda.systemSpatial360RA"); prefs.set(true,forKey:"sda.balance")
  let uri = try assetRoot().appendingPathComponent("ci-360ra.mhas").absoluteString
  _ = try play(uri,"ci-360ra.mhas",0,"ci-360ra")
  let deadline = Date().addingTimeInterval(30)
  var checkedPause = false
  var displayedObjects = 0
  try locked {
   let cover = UIGraphicsImageRenderer(size:CGSize(width:16,height:16)).image { context in
    UIColor.red.setFill(); context.fill(CGRect(x:0,y:0,width:16,height:16))
   }.pngData()!
   setMediaMetadata("ci-360ra",["title":"360RA test","artist":"SDA CI","album":"Spatial test","durationMs":3000.0,"coverUri":"data:image/png;base64,"+cover.base64EncodedString()])
   setMediaMetadata("stale-track",["title":"wrong track"])
   updateNowPlaying()
   let info = MPNowPlayingInfoCenter.default().nowPlayingInfo ?? [:]
   guard info[MPMediaItemPropertyArtist] as? String == "SDA CI", info[MPMediaItemPropertyTitle] as? String == "360RA test",
     info[MPMediaItemPropertyAlbumTitle] as? String == "Spatial test", info[MPMediaItemPropertyArtwork] is MPMediaItemArtwork else { throw SdaError.message("系统路径媒体元数据未发送") }
   _ = try command("balance",["enabled":true])
  }
  while Date() < deadline {
   let complete: [String:Any]? = try locked {
    if let failure { throw SdaError.message(failure) }
    guard let system = systemSpatial else { throw SdaError.message("360RA 未进入系统输出路径") }
    let s = system.status()
    displayedObjects = max(displayedObjects, (try command("objects") as? [String:Any])?.count ?? 0)
    if !checkedPause && system.enqueued > 0 && !done {
     _ = try setPaused(true)
     prefs.set(false,forKey:"sda.systemSpatial360RA")
     return nil
    }
    if done {
     guard checkedPause, displayedObjects == 2, system.enqueued > 0, system.queued == 0,
       s["outputChannels"] as? Int == 12, system.measurementReady else { throw SdaError.message("360RA 系统输出未完成") }
     guard MPNowPlayingInfoCenter.default().playbackState == .stopped,
       duration > 0 else { throw SdaError.message("曲终媒体状态未停止") }
     return ["ok":true,"status":s,"endedStateVerified":true,"pauseClockStable":true,"togglePreservesCurrentRoute":true,
      "allowedMultichannel":system.renderer.allowedAudioSpatializationFormats.contains(.multichannel),
      "physicalSpatialListeningVerified":false,"displayedObjects":displayedObjects,"nowPlayingMetadataVerified":true,"balanceToggleVerified":true,"fullTrackBalancePrepared":system.measurementReady,"firstSubmissionBalanced":system.firstSubmissionBalanced,"measurementComputedForPlayback":true]
    }
    return nil
   }
   if let complete { return complete }
   if locked({isPaused && !done}) {
    Thread.sleep(forTimeInterval:0.15)
    let before = try locked { try command("status") as! [String:Any] }
    Thread.sleep(forTimeInterval:0.15)
    try locked {
     let after = try command("status") as! [String:Any]
     guard before["consumedSamplePos"] as? NSNumber == after["consumedSamplePos"] as? NSNumber,
       systemSpatial != nil else { throw SdaError.message("360RA 暂停或开关重置当前路由") }
     systemSpatial?.restorePendingSamples()
     checkedPause = true; _ = try setPaused(false)
    }
   }
   Thread.sleep(forTimeInterval:0.01)
  }
  throw SdaError.message("360RA 系统空间音频冒烟测试超时")
 }
 #endif
}
