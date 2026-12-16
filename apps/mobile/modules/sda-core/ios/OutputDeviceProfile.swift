import Foundation
import AVFoundation

struct OutputDeviceSelection {
 var name="尚无音频输出"
 var uid=""
 var portType=""
 var bluetoothA2dp=false
 var systemSpatialSupported=false
 var profile="reference"
 var requiresNative=false
 var revision=0
 var settings: [String:Any] {
  ["name":name,"uid":uid,"portType":portType,"bluetoothA2dp":bluetoothA2dp,
   "systemSpatialSupported":systemSpatialSupported,"profile":profile,"revision":revision,
   "wearingStateAvailable":false]
 }
}

extension SdaPlayer {
 // Invoked by native module creation, route/lifecycle notifications and the
 // explicit settings action. File-open/start/render/snapshot never discover a
 // device, compare its name, scan Bluetooth or look up its UID.
 func refreshOutputDeviceSelection() {
  let outputs=AVAudioSession.sharedInstance().currentRoute.outputs
  var selected=OutputDeviceSelection()
  selected.revision=outputDeviceSelection.revision+1
  if outputs.count == 1, let port=outputs.first {
   selected.name=String(port.portName.prefix(128))
   selected.uid=port.uid.utf8.count<=512 ? port.uid : ""
   selected.portType=port.portType.rawValue
   selected.bluetoothA2dp=port.portType == .bluetoothA2DP
   selected.systemSpatialSupported=port.isSpatialAudioEnabled
  }
  let bindings=prefs.dictionary(forKey:"sda.outputDeviceProfiles") as? [String:String] ?? [:]
  let bound=bindings[selected.uid]
  let facts:[String:Any]=["uid":selected.uid,"boundUid":bound == nil ? "" : selected.uid,
   "profile":bound ?? "reference","bluetoothA2dp":selected.bluetoothA2dp]
  if let json=try? json(facts),
     let result=(try? decodeReply(sda_ios_output_device_profile(json))) as? [String:Any] {
   selected.profile=result["profile"] as? String ?? "reference"
   selected.requiresNative=result["requiresNativeBinaural"] as? Bool ?? false
  }
  outputDeviceSelection=selected
  if handle != nil && systemSpatial == nil {
   do { _ = try command("outputDeviceProfile",["profile":selected.profile]) }
   catch { failure=error.localizedDescription;recordPlaybackEvent("outputDeviceProfileError",detail:String(describing:error)) }
  }
 }

 // Reject stale UI actions after the physical output changes. Native selection
 // and the stored per-device preference complete before the JS UI mirrors them.
 func bindOutputDeviceProfile(_ uid:String,_ profile:String) throws -> [String:Any] {
  refreshOutputDeviceSelection()
  guard !uid.isEmpty,uid==outputDeviceSelection.uid,outputDeviceSelection.bluetoothA2dp else {
   throw SdaError.message("当前音频输出已改变，请重新选择耳机配置")
  }
  guard ["reference","sony-wh1000xm5-broad-v1"].contains(profile) else {
   throw SdaError.message("耳机配置无效")
  }
  var bindings=prefs.dictionary(forKey:"sda.outputDeviceProfiles") as? [String:String] ?? [:]
  if profile=="reference" { bindings.removeValue(forKey:uid) } else { bindings[uid]=profile }
  prefs.set(bindings,forKey:"sda.outputDeviceProfiles")
  refreshOutputDeviceSelection()
  return outputDeviceSelection.settings
 }
}
