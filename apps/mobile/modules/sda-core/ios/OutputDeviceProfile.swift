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
  if outputs.count>1 {selected.name="多个音频输出"}
  if outputs.count == 1, let port=outputs.first {
   selected.name=String(port.portName.prefix(128))
   selected.uid=port.uid.utf8.count<=512 ? port.uid : ""
   selected.portType=port.portType.rawValue
   selected.bluetoothA2dp=port.portType == .bluetoothA2DP
   selected.systemSpatialSupported=port.isSpatialAudioEnabled
  }
  let facts:[String:Any]=["platform":"ios","uid":selected.uid,"transport":selected.portType,
   "name":selected.name,"singleOutput":outputs.count==1]
  if let state=try? headphoneProfiles.command("route",facts),let binding=state["selected"] as? [String:Any] {
   selected.profile=binding["id"] as? String ?? "reference"
   selected.requiresNative=selected.profile != "reference"
  }
  outputDeviceSelection=selected
 }

 // Reject stale UI actions after the physical output changes. Native selection
 // and the stored per-device preference complete before the JS UI mirrors them.
 func bindOutputDeviceProfile(_ uid:String,_ profile:String) throws -> [String:Any] {
  refreshOutputDeviceSelection()
  guard !uid.isEmpty,uid==outputDeviceSelection.uid else {
   throw SdaError.message("当前音频输出已改变，请重新选择耳机配置")
  }
  _ = try headphoneProfiles.command("bind",["uid":uid,"id":profile])
  refreshOutputDeviceSelection()
  return outputDeviceSelection.settings
 }
}
