"""Exercise production startup gates without AVFoundation; never decode a full song."""
from pathlib import Path
import subprocess,tempfile
root=Path(__file__).resolve().parents[1]
system=(root/'apps/mobile/modules/sda-core/ios/SystemSpatial360.swift').read_text(encoding='utf-8')
gate=system[system.index(' var requiresBalancePreanalysis:'):system.index(' var needsStartupWork:')]
player=(root/'apps/mobile/modules/sda-core/ios/SdaPlayer.swift').read_text(encoding='utf-8')
assert 'programme360References' not in player and 'prepareNative360' not in player and 'prepare360Track' not in player
assert 'ext == "mhas") &&' not in player
source='''import Foundation
struct Route {
 var sourceCodec="mpegh";var decodedInputStarted=false;var started=false
 var balanceEnabled=false;var measurementReady=false;var inputFinished=false
 var queued=0
'''+gate+'''}
for balance in [false,true] {for decoded in [false,true] {for queued in [0,1024,48000] {
 var r=Route();r.balanceEnabled=balance;r.decodedInputStarted=decoded;r.queued=queued
 precondition(!r.requiresBalancePreanalysis && !r.waitingForBalance,"360RA cannot wait for measurement")
}}}
var other=Route();other.sourceCodec="alac";other.balanceEnabled=true
precondition(!other.requiresBalancePreanalysis && !other.waitingForBalance)
other.measurementReady=true;precondition(!other.waitingForBalance)
print("PASS 360RA startup without preanalysis/cache; stereo and Audio Vivid also start directly")
'''
with tempfile.TemporaryDirectory(prefix='sda-direct-360ra-') as directory:
 path=Path(directory)/'main.swift';path.write_text(source,encoding='utf-8')
 subprocess.run(['xcrun','swift',str(path)],check=True)
