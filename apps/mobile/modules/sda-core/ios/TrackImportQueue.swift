import Foundation

/// File work is serialized separately from playback commands and the player lock.
final class TrackImportQueue {
 let queue = DispatchQueue(label:"app.sda.track-import",qos:.utility)
 private var sessions: [String:Mp4ImportSession] = [:]
 private var closed = false

 func begin(_ source:URL) throws -> (token:String,size:UInt64) {
  dispatchPrecondition(condition:.onQueue(queue))
  guard !closed else {throw SdaError.message("导入模块已关闭")}
  let token=UUID().uuidString
  let output=FileManager.default.temporaryDirectory.appendingPathComponent("sda-import-"+token+".mhas")
  let session=try Mp4ImportSession(source:source,output:output)
  sessions[token]=session
  return (token,session.size)
 }

 func session(_ token:String) throws -> Mp4ImportSession {
  dispatchPrecondition(condition:.onQueue(queue))
  guard !closed,let session=sessions[token] else {throw SdaError.message("导入任务不存在")}
  return session
 }

 func discard(_ token:String) {
  dispatchPrecondition(condition:.onQueue(queue))
  sessions.removeValue(forKey:token)?.discard()
 }

 func close() {
  // Finish queued file operations before closing their handles. Teardown must
  // return without waiting for a long hash/copy/extraction to release the queue.
  queue.async {
   self.closed=true
   for session in self.sessions.values {session.discard()}
   self.sessions.removeAll()
  }
 }
}
