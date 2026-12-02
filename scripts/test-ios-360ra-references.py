"""Exercise production Foundation cache across restarts, routes and source replacement."""
from pathlib import Path
import subprocess,tempfile
root=Path(__file__).resolve().parents[1]
source=(root/"apps/mobile/modules/sda-core/ios/Programme360References.swift").read_text(encoding="utf-8")
tests=r'''
let suite="sda-360ra-reference-test-"+UUID().uuidString
let defaults=UserDefaults(suiteName:suite)!
defer{defaults.removePersistentDomain(forName:suite)}
let directory=FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
try FileManager.default.createDirectory(at:directory,withIntermediateDirectories:true)
defer{try? FileManager.default.removeItem(at:directory)}
let file=directory.appendingPathComponent("song.mhas")
try Data("original source audio".utf8).write(to:file)
let identity=try Programme360References.Identity(file.path)
let hash=String(repeating:"a",count:64)
let first=Programme360References(defaults)
first.store("native-gain-reference",hash:hash,system:false,identity:identity)
precondition(first.value(hash,system:false,identity:identity)=="native-gain-reference")
precondition(first.value(hash,system:true,identity:identity)==nil,"routes must not share incompatible measurements")
first.store("system-gain-reference",hash:hash,system:true,identity:identity)
let reopened=Programme360References(defaults)
precondition(reopened.value(hash,system:false,identity:identity)=="native-gain-reference","restart must not reanalyse")
precondition(reopened.value(hash,system:true,identity:identity)=="system-gain-reference")
try Data("replaced source with different contents".utf8).write(to:file)
let replaced=try Programme360References.Identity(file.path)
precondition(reopened.value(hash,system:false,identity:replaced)==nil,"changed audio must invalidate the old gain")
reopened.remove(hash,system:false)
precondition(reopened.value(hash,system:false,identity:identity)==nil)
precondition(reopened.value(hash,system:true,identity:identity)=="system-gain-reference")
for i in 0..<140 {reopened.store("gain-"+String(i),hash:String(i),system:false,identity:replaced)}
let bounded=Programme360References(defaults)
precondition(bounded.value("0",system:false,identity:replaced)==nil)
precondition(bounded.value("139",system:false,identity:replaced)=="gain-139")
let data=defaults.data(forKey:"sda.360ra.complete-reference.v1")!
let decoded=try JSONSerialization.jsonObject(with:data) as! [String:Any]
precondition(decoded.count==128)
precondition(!String(decoding:data,as:UTF8.self).contains("replaced source with different contents"),"never persist source PCM or media bytes")
defaults.set(Data("invalid reference data".utf8),forKey:"sda.360ra.complete-reference.v1")
precondition(Programme360References(defaults).value("139",system:false,identity:replaced)==nil)
print("PASS 360RA references: replay/restart reuse, route isolation, source replacement, bounded storage, corruption recovery; no audio retained")
'''
with tempfile.TemporaryDirectory(prefix="sda-360ra-references-") as temporary:
 path=Path(temporary)/"main.swift";path.write_text(source+"\n"+tests,encoding="utf-8")
 subprocess.run(["xcrun","swift",str(path)],check=True)
