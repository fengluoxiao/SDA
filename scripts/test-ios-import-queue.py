"""Verify production import ownership without blocking native playback commands."""
from pathlib import Path
import subprocess
import tempfile

root = Path(__file__).resolve().parents[1]
module = (root / 'apps/mobile/modules/sda-core/ios/SdaModule.swift').read_text(encoding='utf-8')
names = ['retainQueueTrack', 'discardPickerCopy', 'discardUnqueuedTrack', 'durationMs',
         'metadata', 'prepareStereoTrack', 'contentHash', 'beginMp4Import',
         'extractMp4ImportNative', 'readMp4Import', 'appendMp4Import',
         'finishMp4Import', 'discardMp4Import']
for name in names:
    start = module.index('AsyncFunction("' + name + '")')
    opening = module.index('{', start)
    end, depth = opening + 1, 1
    while depth:
        depth += (module[end] == '{') - (module[end] == '}')
        end += 1
    assert module[end:].startswith('.runOnQueue(imports.queue)'), name
    if name in names[7:]:
        assert 'player.locked' not in module[opening:end], name
assert 'player.imports' not in module
assert 'imports.close()' in module
play = module[module.index('AsyncFunction("playUri")'):module.index('AsyncFunction("seekTo")')]
assert 'runOnQueue(imports.queue)' not in play

production = (root / 'apps/mobile/modules/sda-core/ios/TrackImportQueue.swift').read_text(encoding='utf-8')
program = '''import Foundation
enum SdaError:Error {case message(String)}
final class Mp4ImportSession {
 static var discarded=0
 let size:UInt64=48
 var closed=false
 init(source:URL,output:URL) throws {}
 func discard(){precondition(!closed);closed=true;Self.discarded+=1}
}
''' + production + '''
let imports=TrackImportQueue()
let job=try imports.queue.sync {try imports.begin(URL(fileURLWithPath:"/test/song.mp4"))}
precondition(job.size==48)
imports.queue.sync {
 do {_ = try imports.session("missing");fatalError("missing session accepted")}catch{}
}
let began=DispatchSemaphore(value:0),release=DispatchSemaphore(value:0)
let played=DispatchSemaphore(value:0),closeReturned=DispatchSemaphore(value:0)
imports.queue.async {
 let session=try! imports.session(job.token)
 began.signal()
 precondition(release.wait(timeout:.now()+5) == .success)
 precondition(!session.closed,"teardown closed a session still doing file work")
}
precondition(began.wait(timeout:.now()+2) == .success)
let playback=DispatchQueue(label:"test.playback-control")
playback.async {played.signal()}
precondition(played.wait(timeout:.now()+2) == .success,"file work blocked playback")
playback.async {imports.close();closeReturned.signal()}
precondition(closeReturned.wait(timeout:.now()+2) == .success,"teardown blocked playback")
precondition(Mp4ImportSession.discarded==0,"active import was discarded early")
release.signal()
imports.queue.sync {
 precondition(Mp4ImportSession.discarded==1)
 do {_ = try imports.session(job.token);fatalError("closed session accepted")}catch{}
 do {_ = try imports.begin(URL(fileURLWithPath:"/test/late.mp4"));fatalError("closed owner accepted import")}catch{}
 imports.discard(job.token)
}
imports.close()
imports.queue.sync {precondition(Mp4ImportSession.discarded==1)}
print("PASS native import queue: playback stays independent, handles close after active work, teardown returns immediately, closed imports rejected")
'''
with tempfile.TemporaryDirectory(prefix='sda-import-queue-') as directory:
    source = Path(directory) / 'main.swift'
    source.write_text(program, encoding='utf-8')
    subprocess.run(['xcrun', 'swift', str(source)], check=True, timeout=45)
