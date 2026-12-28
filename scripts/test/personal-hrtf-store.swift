import Foundation

final class PersonalHeadScanController {
 static func discardAbandonedScans() {}
}

@_cdecl("sda_ios_validate_hrtf")
func personalHrtfStoreTestValidate(_ path: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? { nil }

@_cdecl("sda_ios_prepare_hrtf_diffuse_field")
func personalHrtfStoreTestPrepare(_ path: UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? { nil }

@_cdecl("sda_ios_string_free")
func personalHrtfStoreTestFree(_ text: UnsafeMutablePointer<CChar>?) {}

final class Recorder {
 private let lock = NSLock()
 private var count = 0
 private var paths: [String] = []
 func record(_ path: String) {
  lock.lock(); defer { lock.unlock() }
  count += 1; paths.append(path)
 }
 var calls: Int {
  lock.lock(); defer { lock.unlock() }
  return count
 }
 var recordedPaths: [String] {
  lock.lock(); defer { lock.unlock() }
  return paths
 }
}

final class ErrorList {
 private let lock = NSLock()
 private var values: [Error] = []
 func append(_ error: Error) {
  lock.lock(); defer { lock.unlock() }
  values.append(error)
 }
 var errors: [Error] {
  lock.lock(); defer { lock.unlock() }
  return values
 }
}

@main
struct PersonalHrtfStoreTest {
 static func require(_ ok: Bool, _ text: String) throws {
  if !ok { throw PersonalHrtfError.message(text) }
 }

 static func writeManifest(
  _ url: URL,
  state: String = "unverified",
  sourceName: String = "Old personal profile",
  filter: [String: Any]? = nil
 ) throws {
  var processing: [String: Any] = [
   "preserveMeasurements": true,
   "diffuseField": ["state": state, "perEar": true],
  ]
  if let filter { processing["diffuseFieldFilter"] = filter }
  let manifest: [String: Any] = [
   "sampleRate": 48000,
   "completeSubject": true,
   "personalSofaVersion": 1,
   "source": ["name": sourceName, "method": "imported-sofa"],
   "processing": processing,
   "positions": [["azimuth": 0, "elevation": 0]],
  ]
  try JSONSerialization.data(withJSONObject: manifest, options: [.sortedKeys])
   .write(to: url, options: .atomic)
 }

 static func readManifest(_ url: URL) throws -> [String: Any] {
  guard let manifest = try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any] else {
   throw PersonalHrtfError.message("invalid manifest")
  }
  return manifest
 }

 static func main() throws {
  let root = FileManager.default.temporaryDirectory
   .appendingPathComponent("PersonalHrtfStoreTest-\(UUID().uuidString)", isDirectory: true)
  let suite = "PersonalHrtfStoreTest-\(UUID().uuidString)"
  guard let defaults = UserDefaults(suiteName: suite) else {
   throw PersonalHrtfError.message("cannot create test defaults")
  }
  try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
  defer {
   defaults.removePersistentDomain(forName: suite)
   try? FileManager.default.removeItem(at: root)
  }

  let id = "personal-\(String(repeating: "a", count: 64))"
  let profile = root.appendingPathComponent(id, isDirectory: true)
  let manifestURL = profile.appendingPathComponent("hrtf-set.json")
  try FileManager.default.createDirectory(at: profile, withIntermediateDirectories: true)
  try writeManifest(manifestURL)
  defaults.set(id, forKey: PersonalHrtfStore.key)
  let recorder = Recorder()
  let environment = PersonalHrtfStore.Environment(
   root: { root },
   defaults: defaults,
   prepare: { path in
    recorder.record(path)
    Thread.sleep(forTimeInterval: 0.03)
    var manifest = try PersonalHrtfStoreTest.readManifest(URL(fileURLWithPath: path))
    var processing = manifest["processing"] as? [String: Any] ?? [:]
    var field = processing["diffuseField"] as? [String: Any] ?? [:]
    field["preparation"] = "sda-hdf-dtf-v1"
    field["method"] = "sda-hdf-dtf-v1"
    processing["diffuseField"] = field
    processing["diffuseFieldFilter"] = ["schemaVersion": 1]
    manifest["processing"] = processing
    try JSONSerialization.data(withJSONObject: manifest, options: [.sortedKeys])
     .write(to: URL(fileURLWithPath: path), options: .atomic)
   }
  )
  try require(
   !PersonalHrtfStore.requiresDiffuseFieldPreparation(
    processing: ["diffuseFieldFilter": ["schemaVersion": 1]],
    source: nil
   ),
   "prepared filter requested another preparation"
  )
  try require(
   !PersonalHrtfStore.requiresDiffuseFieldPreparation(
    processing: ["diffuseField": ["state": "publisher-equalized"]],
    source: ["name": "SADIE II"]
   ),
   "publisher-equalized profile requested a residual filter"
  )
  try require(
   !PersonalHrtfStore.requiresDiffuseFieldPreparation(
    processing: [:],
    source: ["name": "SADIE II"]
   ),
   "legacy SADIE II profile requested a residual filter"
  )
  try require(
   PersonalHrtfStore.requiresDiffuseFieldPreparation(
    processing: ["diffuseField": ["state": "unverified"]],
    source: ["name": "SADIE II"]
   ),
   "explicit unverified SADIE profile skipped preparation"
  )

  // Concurrent startup/status reads must serialize and migrate an old selected
  // profile exactly once before returning a path to the native engine.
  let failures = ErrorList()
  DispatchQueue.concurrentPerform(iterations: 8) { _ in
   do {
    let selected = try PersonalHrtfStore.selectedPath(environment: environment)
    try PersonalHrtfStoreTest.require(selected == manifestURL.path, "selected path changed")
   } catch {
    failures.append(error)
   }
  }
  try require(failures.errors.isEmpty, "concurrent selectedPath failed: \(failures.errors)")
  try require(recorder.calls == 1, "legacy profile prepared \(recorder.calls) times")
  try require(recorder.recordedPaths == [manifestURL.path], "prepared the wrong profile")
  let migrated = try readManifest(manifestURL)
  let migratedProcessing = migrated["processing"] as? [String: Any]
  try require(migratedProcessing?["diffuseFieldFilter"] is [String: Any], "filter was not persisted")

  _ = try PersonalHrtfStore.selectedPath(environment: environment)
  try require(recorder.calls == 1, "already prepared profile was prepared again")

  let oldIncoming = try JSONSerialization.data(withJSONObject: [
   "sampleRate": 48000,
   "completeSubject": true,
   "personalSofaVersion": 1,
   "source": ["name": "Old personal profile", "method": "imported-sofa"],
   "processing": [
    "preserveMeasurements": true,
    "diffuseField": ["state": "unverified", "perEar": true],
   ],
   "positions": [["azimuth": 0, "elevation": 0]],
  ], options: [.sortedKeys])
  let migratedData = try Data(contentsOf: manifestURL)
  try require(
   try PersonalHrtfStore.manifestsMatch(existing: migratedData, incoming: oldIncoming, incomingHasFilter: false),
   "pre-migration archive no longer matches its migrated profile"
  )
  var noField = try JSONSerialization.jsonObject(with: oldIncoming) as! [String: Any]
  var noFieldProcessing = noField["processing"] as! [String: Any]
  noFieldProcessing.removeValue(forKey: "diffuseField")
  noField["processing"] = noFieldProcessing
  let noFieldIncoming = try JSONSerialization.data(withJSONObject: noField, options: [.sortedKeys])
  try require(
   try PersonalHrtfStore.manifestsMatch(existing: migratedData, incoming: noFieldIncoming, incomingHasFilter: false),
   "old archive without diffuseField metadata no longer matches its migrated profile"
  )
  var changed = try JSONSerialization.jsonObject(with: oldIncoming) as! [String: Any]
  changed["source"] = ["name": "Different profile", "method": "imported-sofa"]
  let changedData = try JSONSerialization.data(withJSONObject: changed, options: [.sortedKeys])
  try require(
   !(try PersonalHrtfStore.manifestsMatch(existing: migratedData, incoming: changedData, incomingHasFilter: false)),
   "changed profile matched the installed profile"
  )

  let equalizedID = "personal-\(String(repeating: "b", count: 64))"
  let equalizedProfile = root.appendingPathComponent(equalizedID, isDirectory: true)
  try FileManager.default.createDirectory(at: equalizedProfile, withIntermediateDirectories: true)
  try writeManifest(equalizedProfile.appendingPathComponent("hrtf-set.json"), state: "publisher-equalized")
  defaults.set(equalizedID, forKey: PersonalHrtfStore.key)
  _ = try PersonalHrtfStore.selectedPath(environment: environment)
  try require(recorder.calls == 1, "publisher-equalized profile requested a residual filter")

  let explicitID = "personal-\(String(repeating: "c", count: 64))"
  let explicitProfile = root.appendingPathComponent(explicitID, isDirectory: true)
  try FileManager.default.createDirectory(at: explicitProfile, withIntermediateDirectories: true)
  try writeManifest(
   explicitProfile.appendingPathComponent("hrtf-set.json"),
   state: "unverified",
   sourceName: "SADIE II"
  )
  defaults.set(explicitID, forKey: PersonalHrtfStore.key)
  _ = try PersonalHrtfStore.selectedPath(environment: environment)
  try require(recorder.calls == 2, "explicit unverified SADIE profile skipped preparation")

  print("PersonalHrtfStore: locked startup migration, idempotence, publisher-equalized skip and archive comparison passed.")
 }
}
