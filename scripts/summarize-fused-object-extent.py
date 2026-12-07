"""Evaluate the fused native filter using the preceding experiment's gates."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('output', type=Path)
args = parser.parse_args()
repo = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('short', repo/'scripts/summarize-short-extent-compensation.py')
short = importlib.util.module_from_spec(spec)
spec.loader.exec_module(short)
raw = args.output/'short-compensation.json'
data = json.loads(raw.read_text(encoding='utf-8'))
assert len(data['scenes']) == 62
rows = []
for scene in data['scenes']:
    candidate = next(v for v in scene['variants'] if v['name'] == 'erb025-cap9')['production']
    assert candidate['nativeIntegrationRelativeError'] < 1e-5
    assert candidate['taps'] == 1536
    rows.append(dict(scene, variants=[dict(candidate, name='production')]))
groups = {g: short.metrics([s for s in rows if g == 'all' or s['group'] == g], 'production')
          for g in ('selection', 'reusedValidation', 'priorFreshValidation', 'freshValidation', 'all')}
passed = all(all(group[field].values()) for group in groups.values()
             for field in ('gates', 'additionalChecks'))
result = dict(baseline=data['baseline'], algorithm='native-covariance-extent-erb025-cap9-fused-v1',
              scenes=len(rows), groups=groups, passed=passed, coefficientTaps=1536,
              prototypeDelayRemovedSamples=128, extraRuntimeDelaySamples=0,
              nativeIntegrationMaximumRelativeError=max(s['variants'][0]['nativeIntegrationRelativeError'] for s in rows),
              rawSha256=hashlib.sha256(raw.read_bytes()).hexdigest(),
              sources={name: hashlib.sha256((repo/name).read_bytes()).hexdigest() for name in (
                  'apps/native-renderer/src/object_extent.rs', 'apps/native-renderer/src/hrtf.rs',
                  'apps/native-renderer/src/short_extent_compensation.rs')},
              deviceListeningVerified=False, referenceIsUncorrelatedSubsourceModel=True)
(args.output/'fused-summary.json').write_text(json.dumps(result, indent=2)+'\n', encoding='utf-8')
print(json.dumps(result, indent=2))
assert passed, 'Fused native filter failed an unchanged gate'
