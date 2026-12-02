from pathlib import Path
import subprocess,tempfile
root=Path(__file__).resolve().parents[1]
source=(root/'apps/mobile/modules/sda-core/ios/SdaPlayer.swift').read_text(encoding='utf-8')
prepare=source[source.index(' func prepareStereoTrack('):source.index(' func requestSeek(')]
assert 'measureNativeStereoReference' not in source and 'loadedProgrammeReferences' not in source
assert 'prepareStereoTrack?.' not in (root/'apps/mobile/App.tsx').read_text(encoding='utf-8')
program='''import Foundation
enum SdaError:Error {case message(String)}
final class Probe {
'''+prepare+'''}
let p=Probe();let hash=String(repeating:"a",count:64)
for name in ["a.mp3","a.m4a","a.av3a","a.mhas"] {
 for _ in 0..<8 {try p.prepareStereoTrack("file:///no-audio-decoding-required",name,hash)}
}
do {try p.prepareStereoTrack("https://invalid","a.mp3",hash);fatalError("must reject remote URL")}catch{}
do {try p.prepareStereoTrack("file:///test","a.av3a","invalid");fatalError("must reject invalid identity")}catch{}
print("PASS opening/repeating stereo, Audio Vivid and 360RA requests without analysis or retained references")
'''
with tempfile.TemporaryDirectory(prefix='sda-direct-programme-') as directory:
 path=Path(directory)/'main.swift';path.write_text(program,encoding='utf-8')
 subprocess.run(['xcrun','swift',str(path)],check=True)
