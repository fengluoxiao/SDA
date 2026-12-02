import Foundation

// Only complete scalar references are retained. The source identity and route
// must still match; no PCM, object timeline or decoded audio is saved.
final class Programme360References {
 struct Identity: Codable, Equatable {
  let path: String; let bytes: UInt64; let modified: Date
  init(_ path: String) throws {
   let url=URL(fileURLWithPath:path).standardizedFileURL
   let attrs=try FileManager.default.attributesOfItem(atPath:url.path)
   self.path=url.path;bytes=(attrs[.size] as? NSNumber)?.uint64Value ?? 0
   modified=attrs[.modificationDate] as? Date ?? .distantPast
  }
 }
 private struct Entry: Codable { let identity:Identity;let value:String;let updated:Date }
 private let defaults:UserDefaults
 private static let key="sda.360ra.complete-reference.v1"
 private var entries:[String:Entry]
 init(_ defaults:UserDefaults) {
  self.defaults=defaults
  entries=defaults.data(forKey:Self.key).flatMap{try? JSONDecoder().decode([String:Entry].self,from:$0)} ?? [:]
 }
 private func routeKey(_ hash:String,_ system:Bool)->String { hash+(system ? ":system714" : ":native") }
 func value(_ hash:String,system:Bool,identity:Identity)->String? {
  guard let entry=entries[routeKey(hash,system)],entry.identity==identity else{return nil}
  return entry.value
 }
 func store(_ value:String,hash:String,system:Bool,identity:Identity) {
  entries[routeKey(hash,system)]=Entry(identity:identity,value:value,updated:Date())
  if entries.count>128 {
   for entry in entries.sorted(by:{$0.value.updated<$1.value.updated}).prefix(entries.count-128){entries.removeValue(forKey:entry.key)}
  }
  save()
 }
 func remove(_ hash:String,system:Bool) {entries.removeValue(forKey:routeKey(hash,system));save()}
 private func save(){if let data=try? JSONEncoder().encode(entries){defaults.set(data,forKey:Self.key)}}
}
