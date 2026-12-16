import Foundation
import UIKit
import Darwin

/// Profile files and bindings belong to the app, not a song or import session.
/// The mobile interface exposes immutable imports; all editing lives on desktop.
final class HeadphoneProfiles {
 let handle:UInt64
 let imports=DispatchQueue(label:"sda.headphone.import",qos:.userInitiated)
 init() {
  let root=FileManager.default.urls(for:.applicationSupportDirectory,in:.userDomainMask)[0]
   .appendingPathComponent("HeadphoneProfiles",isDirectory:true)
  handle=sda_headphone_create(root.path)
 }
 deinit {sda_headphone_destroy(handle)}
 func command(_ op:String,_ args:[String:Any]=[:]) throws -> [String:Any] {
  guard handle != 0 else {throw SdaError.message("耳机配置库无法创建")}
  let data=try JSONSerialization.data(withJSONObject:args)
  guard let input=String(data:data,encoding:.utf8),let p=sda_headphone_command(handle,op,input) else {throw SdaError.message("耳机配置服务未响应")}
  defer {sda_headphone_string_free(p)}
  let result=try JSONSerialization.jsonObject(with:Data(String(cString:p).utf8)) as? [String:Any]
  guard result?["ok"] as? Bool == true,let value=result?["value"] as? [String:Any] else {
   throw SdaError.message(result?["error"] as? String ?? "耳机配置无效")
  }
  return value
 }
 var requiresNativeRenderer:Bool {(try? command("selection")["requiresNativeRenderer"] as? Bool) ?? false}
 func importFile(_ uri:String) throws -> [String:Any] {
  guard let url=URL(string:uri),url.isFileURL,url.pathExtension.lowercased()=="sdaheadphone" else {throw SdaError.message("请选择 .sdaheadphone 文件")}
  let scoped=url.startAccessingSecurityScopedResource()
  defer {if scoped {url.stopAccessingSecurityScopedResource()}}
  var failure:Error?;var value:[String:Any]?;var coordinatorError:NSError?
  NSFileCoordinator().coordinate(readingItemAt:url,options:[],error:&coordinatorError) { coordinated in
   do {value=try command("import",["path":coordinated.path])} catch {failure=error}
  }
  if let failure {throw failure};if let coordinatorError {throw coordinatorError}
  guard let value else {throw SdaError.message("耳机配置文件无法读取")}
  PlaybackStorage.discardPicker(url)
  return value
 }
 func debugState() throws -> [String:Any] {
  var result=try command("debugStatus")
  guard result["enabled"] as? Bool == true else {result["addresses"]=[String]();return result}
  var addresses=[String]();var first:UnsafeMutablePointer<ifaddrs>?
  if getifaddrs(&first)==0 {
   defer {freeifaddrs(first)}
   var item=first
   while let node=item {
    defer {item=node.pointee.ifa_next}
    guard let addr=node.pointee.ifa_addr else {continue}
    let name=String(cString:node.pointee.ifa_name)
    guard name.hasPrefix("en") || name.hasPrefix("bridge") || name.hasPrefix("ap") else {continue}
    let family=Int32(addr.pointee.sa_family)
    guard family==AF_INET || family==AF_INET6 else {continue}
    var host=[CChar](repeating:0,count:Int(NI_MAXHOST))
    if getnameinfo(addr,socklen_t(addr.pointee.sa_len),&host,socklen_t(host.count),nil,0,NI_NUMERICHOST)==0 {
     let value=String(cString:host)
     if !value.hasPrefix("fe80:") && !value.contains("%") {addresses.append(family==AF_INET6 ? "["+value+"]" : value)}
    }
   }
  }
  result["addresses"]=Array(Set(addresses)).sorted()
  return result
 }
 func copyDebugConnection() throws {
  let state=try debugState()
  guard state["enabled"] as? Bool == true,let host=(state["addresses"] as? [String])?.first else {throw SdaError.message("请连接局域网并开启电脑调试")}
  let info:[String:Any]=["kind":"sdaheadphone-debug/1","endpoint":"https://\(host):\(state["port"] ?? 45873)","fingerprint":state["fingerprint"] ?? "","code":state["code"] ?? ""]
  let text=String(data:try JSONSerialization.data(withJSONObject:info),encoding:.utf8)
  DispatchQueue.main.async {UIPasteboard.general.string=text}
 }
 func exportFile(_ id:String) throws -> [String:Any] {
  let url=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString+".sdaheadphone")
  let value=try command("export",["id":id,"path":url.path])
  return ["uri":url.absoluteString,"fileSha256":value["fileSha256"] ?? ""]
 }
}
