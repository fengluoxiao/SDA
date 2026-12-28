#!/usr/bin/env python3
"""Verify real desktop payload architecture, version, native provenance and installer contents."""
import argparse
import functools
import hashlib
import json
import math
import os
from pathlib import Path
import plistlib
import re
import struct
import subprocess
import tempfile

CPU = {0x1000007: 'x64', 0x100000c: 'arm64', 0x8664: 'x64', 0xaa64: 'arm64'}
DIFFUSE_FIELD_METHOD = 'sda-hdf-dtf-v1'
DIFFUSE_FIELD_TAPS = 257
SHARED_CLARITY_FREQUENCIES = (500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0)
_SHARED_CLARITY_FFT_TABLES = None

def repository_root():
    return Path(os.environ.get('GITHUB_WORKSPACE', Path(__file__).resolve().parents[1]))

def _shared_clarity_fft_tables():
    global _SHARED_CLARITY_FFT_TABLES
    if _SHARED_CLARITY_FFT_TABLES is not None:
        return _SHARED_CLARITY_FFT_TABLES
    size = 4096
    bit_reversed = []
    for index in range(size):
        value = index
        reversed_index = 0
        for _ in range(12):
            reversed_index = (reversed_index << 1) | (value & 1)
            value >>= 1
        bit_reversed.append(reversed_index)
    stages = []
    length = 2
    while length <= size:
        angle = 2.0 * math.pi / length
        step = complex(math.cos(angle), math.sin(angle))
        twiddle = complex(1.0, 0.0)
        values = []
        for _ in range(length // 2):
            values.append(twiddle)
            twiddle *= step
        stages.append((length, length // 2, values))
        length <<= 1
    _SHARED_CLARITY_FFT_TABLES = (size, bit_reversed, stages)
    return _SHARED_CLARITY_FFT_TABLES

def _shared_clarity_inverse_fft(values):
    size, bit_reversed, stages = _shared_clarity_fft_tables()
    for index, target in enumerate(bit_reversed):
        if index < target:
            values[index], values[target] = values[target], values[index]
    for length, half, twiddles in stages:
        for start in range(0, size, length):
            for offset in range(half):
                left = values[start + offset]
                right = values[start + offset + half] * twiddles[offset]
                values[start + offset] = left + right
                values[start + offset + half] = left - right

def _shared_clarity_vector(azimuth, elevation):
    azimuth = math.radians(azimuth)
    elevation = math.radians(elevation)
    return (
        math.sin(azimuth) * math.cos(elevation),
        math.cos(azimuth) * math.cos(elevation),
        math.sin(elevation),
    )

@functools.lru_cache(maxsize=None)
def _shared_clarity_recipe(path):
    recipe = json.loads(Path(path).read_text(encoding='utf-8'))
    return tuple(recipe['points'])

def _shared_clarity_curve(azimuth, elevation, recipe):
    if abs(azimuth) <= 45.0:
        return [0.0] * 7
    position = (abs(azimuth) - 45.0) / 30.0
    position = max(0.0, min(1.0, position))
    gate = position * position * (3.0 - 2.0 * position)
    direction = _shared_clarity_vector(azimuth, elevation)
    totals = [0.0] * 7
    weight_sum = 0.0
    for point in recipe:
        neighbor = _shared_clarity_vector(point['azimuth'], point['elevation'])
        distance = sum((left - right) ** 2 for left, right in zip(direction, neighbor))
        if distance < 1e-16:
            return [value * gate for value in point['gainsDb']]
        weight = 1.0 / (distance * distance)
        weight_sum += weight
        for index in range(7):
            totals[index] += weight * point['gainsDb'][index]
    return [max(-3.0, min(3.0, value / weight_sum * gate)) for value in totals]

def _shared_clarity_interpolate(gains, frequency):
    for index in range(1, 7):
        if frequency <= SHARED_CLARITY_FREQUENCIES[index]:
            low = SHARED_CLARITY_FREQUENCIES[index - 1]
            high = SHARED_CLARITY_FREQUENCIES[index]
            ratio = math.log(frequency / low) / math.log(high / low)
            return gains[index - 1] + ratio * (gains[index] - gains[index - 1])
    return gains[6]

def _shared_clarity_filter(gains):
    spectrum = [0j] * 4096
    for bin_index in range(2049):
        frequency = bin_index * 48000.0 / 4096.0
        decibels = 0.0 if frequency <= 500.0 or frequency >= 2000.0 else _shared_clarity_interpolate(gains, frequency)
        amplitude = 10.0 ** (decibels / 20.0)
        spectrum[bin_index] = complex(amplitude, 0.0)
        if 0 < bin_index < 2048:
            spectrum[4096 - bin_index] = complex(amplitude, 0.0)
    _shared_clarity_inverse_fft(spectrum)
    taps = []
    for index in range(257):
        sample = (index + 4096 - 128) % 4096
        window = 0.5 - 0.5 * math.cos(math.tau * index / 256.0)
        taps.append(spectrum[sample].real / 4096.0 * window)
    total = sum(taps)
    return [value / total for value in taps]

def _shared_clarity_process(samples, taps):
    output = [0.0] * (len(samples) + 256)
    for index, sample in enumerate(samples):
        if sample != 0.0:
            for tap_index, tap in enumerate(taps):
                output[index + tap_index] += sample * tap
    assert all(abs(value) <= 1e-12 for value in output[:128]), 'unsupported clarity early response'
    return list(struct.unpack(f'<{len(output) - 128}f', struct.pack(f'<{len(output) - 128}f', *output[128:])))

def _safe_asset_name(value, label):
    assert isinstance(value, str) and value and Path(value).name == value and all(separator not in value for separator in ('\\', '/', ':', '\0')) and value not in ('.', '..'), f'{label}: unsafe asset path'

def prepared_hrtf_source_sha256(manifest, read_file, recipe_path=None):
    positions = manifest.get('positions')
    assert isinstance(positions, list) and positions, 'HRTF manifest has no positions'
    clarity = manifest.get('sharedClarityVersion') == 1
    recipe = _shared_clarity_recipe(str(recipe_path)) if clarity else None
    assert not clarity or recipe_path is not None, 'shared clarity recipe path is required'
    bank = []
    for position in positions:
        azimuth = position.get('azimuth')
        elevation = position.get('elevation')
        assert isinstance(azimuth, (int, float)) and not isinstance(azimuth, bool) and math.isfinite(azimuth), 'invalid HRTF azimuth'
        assert isinstance(elevation, (int, float)) and not isinstance(elevation, bool) and math.isfinite(elevation), 'invalid HRTF elevation'
        dry_name, wet_name = position.get('dry'), position.get('wet')
        _safe_asset_name(dry_name, 'dry HRTF')
        _safe_asset_name(wet_name, 'wet HRTF')
        raw_dry, raw_wet = read_file(dry_name), read_file(wet_name)
        assert len(raw_dry) >= 8 and len(raw_dry) % 8 == 0, f'{dry_name}: invalid packed stereo HRIR'
        assert len(raw_wet) >= 8 and len(raw_wet) % 8 == 0, f'{wet_name}: invalid packed stereo HRIR'
        dry = list(struct.unpack(f'<{len(raw_dry) // 4}f', raw_dry))
        wet = list(struct.unpack(f'<{len(raw_wet) // 4}f', raw_wet))
        if clarity:
            assert len(dry) % 2 == 0 and len(wet) == len(dry), 'shared clarity requires matching stereo HRIRs'
            if manifest.get('measuredResponseVersion') is not None:
                assert len(dry) == 1024 and raw_wet == raw_dry, 'Invalid measured response samples'
            gains = _shared_clarity_curve(azimuth, elevation, recipe)
            if any(abs(gain) >= 1e-12 for gain in gains):
                taps = _shared_clarity_filter(gains)
            else:
                taps = [0.0] * 257
                taps[128] = 1.0
            half = len(dry) // 2
            dry = _shared_clarity_process(dry[:half], taps) + _shared_clarity_process(dry[half:], taps)
            wet = dry
        bank.append((float(azimuth), float(elevation), dry, wet))
    digest = hashlib.sha256()
    digest.update(b'sda-hrtf-dfe-source-v1\0')
    digest.update(struct.pack('<Q', len(bank)))
    for azimuth, elevation, dry, wet in bank:
        digest.update(struct.pack('<dd', azimuth, elevation))
        for samples in (dry, wet):
            digest.update(struct.pack('<Q', len(samples)))
            digest.update(struct.pack(f'<{len(samples)}f', *samples))
    return digest.hexdigest()

def directory_reader(directory):
    cache = {}
    def read_file(name):
        _safe_asset_name(name, 'HRTF asset')
        if name not in cache:
            cache[name] = (directory / name).read_bytes()
        return cache[name]
    return read_file

def diffuse_field_ear_bytes(values, label):
    assert isinstance(values, list) and len(values) == DIFFUSE_FIELD_TAPS, f'{label}: expected {DIFFUSE_FIELD_TAPS} taps'
    packed = bytearray()
    for index, value in enumerate(values):
        assert isinstance(value, (int, float)) and not isinstance(value, bool), f'{label}: coefficient {index} is not numeric'
        try:
            encoded = struct.pack('<f', float(value))
        except (OverflowError, struct.error) as error:
            raise AssertionError(f'{label}: coefficient {index} is outside finite f32') from error
        assert math.isfinite(struct.unpack('<f', encoded)[0]), f'{label}: coefficient {index} is not finite'
        packed.extend(encoded)
    return bytes(packed)
def validate_apple_diffuse_field_filter(manifest, label, read_file, recipe_path):
    processing = manifest.get('processing')
    field = processing.get('diffuseField') if isinstance(processing, dict) else None
    filter_data = processing.get('diffuseFieldFilter') if isinstance(processing, dict) else None
    assert isinstance(field, dict), f'{label}: missing diffuseField metadata'
    assert field.get('state') == 'unverified', f'{label}: diffuseField state must be unverified'
    assert field.get('preparation') == DIFFUSE_FIELD_METHOD, f'{label}: diffuseField preparation mismatch'
    assert field.get('method') == DIFFUSE_FIELD_METHOD, f'{label}: diffuseField method mismatch'
    assert field.get('perEar') is True, f'{label}: diffuseField must be per-ear'
    assert isinstance(filter_data, dict), f'{label}: missing diffuseFieldFilter'
    assert type(filter_data.get('schemaVersion')) is int and filter_data['schemaVersion'] == 1, f'{label}: unsupported filter schemaVersion'
    assert filter_data.get('method') == DIFFUSE_FIELD_METHOD, f'{label}: filter method mismatch'
    assert type(manifest.get('sampleRate')) is int and manifest['sampleRate'] == 48000, f'{label}: HRTF sampleRate mismatch'
    assert type(filter_data.get('sampleRate')) is int and filter_data['sampleRate'] == 48000, f'{label}: filter sampleRate mismatch'
    assert type(filter_data.get('taps')) is int and filter_data['taps'] == DIFFUSE_FIELD_TAPS, f'{label}: filter taps mismatch'
    for key in ('sourceSha256', 'filterSha256'):
        value = filter_data.get(key)
        assert isinstance(value, str) and re.fullmatch(r'[a-f0-9]{64}', value), f'{label}: invalid {key}'
    coefficients = (diffuse_field_ear_bytes(filter_data.get('left'), f'{label} left')
                    + diffuse_field_ear_bytes(filter_data.get('right'), f'{label} right'))
    expected = hashlib.sha256(b'sda-hdf-dtf-v1\0' + coefficients).hexdigest()
    assert filter_data['filterSha256'] == expected, f'{label}: filterSha256 does not match coefficients'
    for position in manifest.get('positions', []):
        for kind in ('dry', 'wet'):
            name = position.get(kind)
            _safe_asset_name(name, f'{label} {kind}')
            expected_asset = position.get('assets', {}).get(kind, {}).get('sha256')
            assert isinstance(expected_asset, str) and hashlib.sha256(read_file(name)).hexdigest() == expected_asset, f'{label}: {name} hash mismatch'
    actual_source = prepared_hrtf_source_sha256(manifest, read_file, recipe_path)
    assert filter_data['sourceSha256'] == actual_source, f'{label}: sourceSha256 does not match the HRIR samples'
def architectures(data):
    if data[:2] == b'MZ':
        at = struct.unpack_from('<I', data, 0x3c)[0]
        if data[at:at+4] != bytes([80,69,0,0]): raise ValueError('Invalid PE signature')
        return {CPU.get(struct.unpack_from('<H', data, at+4)[0], 'unsupported')}
    if data[:4] in (b'\xcf\xfa\xed\xfe',b'\xfe\xed\xfa\xcf'):
        return {CPU.get(struct.unpack_from('<I' if data[0]==0xcf else '>I',data,4)[0],'unsupported')}
    if data[:4] in (b'\xca\xfe\xba\xbe',b'\xca\xfe\xba\xbf'):
        count=struct.unpack_from('>I',data,4)[0]; stride=32 if data[3]==0xbf else 20
        if count>16: raise ValueError('Invalid fat architecture count')
        return {CPU.get(struct.unpack_from('>I',data,8+i*stride)[0],'unsupported') for i in range(count)}
    raise ValueError('Unknown executable format')
def sha(path):
    with path.open('rb') as stream:return hashlib.file_digest(stream,'sha256').hexdigest()
def asar_header(path):
    with path.open('rb') as f:
        sizes=struct.unpack('<4I',f.read(16)); assert sizes[0]==4 and sizes[3]<64*1024*1024
        return json.loads(f.read(sizes[3]))
def asar_package(path):
    with path.open('rb') as f:
        sizes=struct.unpack('<4I',f.read(16)); assert sizes[0]==4 and sizes[3]<64*1024*1024
        header=json.loads(f.read(sizes[3])); item=header['files']['package.json'];assert not item.get('unpacked')
        f.seek(8+sizes[1]+int(item['offset']));return json.loads(f.read(item['size']))
def validate_package_metadata(pkg, version):
    assert pkg['version']==version and Path(pkg.get('main','')).as_posix()=='main.cjs'
def verify_source_worker(resources):
    worker=resources/'app.asar.unpacked/upmix-export-worker.cjs'
    assert worker.is_file(),'Complete-source analysis worker missing from installer'
    content=worker.read_bytes()
    for marker in [b'referenceLoudnessJson',b'source-rate-full-track-reference-v1']:
        assert marker in content,'Stale or incomplete source-analysis worker'
    return worker
def verify_desktop_diffuse_field_script(resources, header):
    name='personal-hrtf-diffuse-field.cjs'
    entry=header.get('files',{}).get(name)
    assert isinstance(entry,dict) and entry.get('unpacked') is True,f'{name} must be unpacked from app.asar'
    helper=resources/'app.asar.unpacked'/name
    assert helper.is_file(),f'{name} missing from app.asar.unpacked'
    content=helper.read_bytes()
    digest=hashlib.sha256(content).hexdigest()
    assert entry.get('size')==len(content),f'{name} size does not match app.asar'
    integrity=entry.get('integrity')
    assert isinstance(integrity,dict) and integrity.get('algorithm')=='SHA256' and integrity.get('hash')==digest,f'{name} does not match app.asar integrity'
    block_size=integrity.get('blockSize')
    assert type(block_size) is int and block_size>0,f'{name} app.asar integrity block size is invalid'
    expected_blocks=[hashlib.sha256(content[offset:offset+block_size]).hexdigest() for offset in range(0,len(content),block_size)]
    assert integrity.get('blocks')==expected_blocks,f'{name} does not match app.asar integrity blocks'
    source=repository_root()/'apps/desktop'/name
    assert source.is_file(),f'{name} source missing from checkout'
    assert digest==sha(source),f'{name} does not match the packaged source'
    for marker in (b'SdaPrepareDiffuseField',b'prepare_diffuse_field_filter'):
        assert marker in content,f'{name} is missing diffuse-field helper logic'
    return helper
def verify_native_helper_hashes(info, roles):
    for role, field in (('renderer', 'sha256'), ('room', 'roomReferenceSha256'), ('diffuseField', 'diffuseFieldHelperSha256')):
        assert role in roles and roles[role].is_file(), f'{role}: native helper missing from installer'
        assert info.get(field) == sha(roles[role]), f'{role}: native helper hash mismatch'
def verify_payload(app, platform, arch, commit, version):
    resources=app/'resources' if platform=='Windows' else app/'Contents/Resources'
    suffix='.exe' if platform=='Windows' else ''
    roles={'app':app/'SDA.exe' if platform=='Windows' else app/'Contents/MacOS/SDA',
           'renderer':resources/'native-renderer'/('SdaNativeRenderer'+suffix),
           'room':resources/'native-renderer'/('SdaRoomReference'+suffix),
           'diffuseField':resources/'native-renderer'/('SdaPrepareDiffuseField'+suffix),
           'headTracking':resources/'head-tracking-helper'/('SdaAirPodsHeadTracking'+suffix),
           'ffmpeg':resources/'audio-encoder'/('ffmpeg'+suffix)}
    for role,path in roles.items():
        with path.open('rb') as f: data=f.read(65536)
        assert arch in architectures(data), f'{role}: wrong architecture {architectures(data)}, expected {arch}'
    info=json.loads((resources/'native-renderer/build-info.json').read_text(encoding='utf-8'))
    assert info['sdaSpatialIntegratedReference'] is True
    for family in ['hrtf','hrtf-dense']:
        manifest=json.loads((resources/'native-renderer/hrtf-assets'/family/'hrtf-set.json').read_text(encoding='utf-8'))
        assert manifest['sharedReferenceVersion']==1
        assert manifest.get('subjectId')=='apple-public-hrtfhq', f'{family}: expected Apple measured HRTF manifest'
        validate_apple_diffuse_field_filter(
            manifest,
            family,
            directory_reader(resources/'native-renderer/hrtf-assets'/family),
            repository_root()/'apps/native-renderer/assets/shared-clarity/recipe.json',
        )
    assert info['referenceMonitorAlgorithm']=='genelec8351b-reference-room-v1'
    assert info['referenceCoefficientsSha256']==sha(Path(os.environ.get('GITHUB_WORKSPACE',Path(__file__).resolve().parents[1]))/'apps/native-renderer/assets/genelec-reference/coefficients.f32')
    reference=resources/'native-renderer/genelec-reference'
    assert sha(reference/'coefficients.f32')==info['referenceCoefficientsSha256']
    assert json.loads((reference/'manifest.json').read_text(encoding='utf-8'))['coefficientsSha256']==info['referenceCoefficientsSha256']
    for name in ['coefficients.f32','manifest.json','NOTICE.md']:roles['reference/'+name]=reference/name
    assert info['sourceCommit']==commit,'Wrong native renderer source'
    verify_native_helper_hashes(info,roles)
    binary=roles['renderer'].read_bytes()
    for marker in [info['referenceMonitorAlgorithm'].encode(),commit.encode(),b'bedExportReady',b'SDAR Bed Channel with Objects',b'nativeFilePlayback',b'nativeProgrammeReference']:assert marker in binary,marker
    asar=resources/'app.asar'
    pkg=asar_package(asar);validate_package_metadata(pkg,version)
    roles['personalDiffuseField']=verify_desktop_diffuse_field_script(resources,asar_header(asar))
    if platform=='macOS':
        p=plistlib.loads((app/'Contents/Info.plist').read_bytes());assert p['CFBundleShortVersionString']==version
    if platform=='Windows' and arch=='arm64':assert not (resources/'head-tracking-driver').exists(),'x64 kernel driver in ARM64 package'
    roles['asar']=asar
    roles['sourceReferenceWorker']=verify_source_worker(resources)
    return {role:{'path':path.relative_to(app).as_posix(),'sha256':sha(path)} for role,path in roles.items()}
def inspect_container(installer, platform, arch, commit, version):
    if platform=='Windows':
        with tempfile.TemporaryDirectory(prefix='sda-release-inspect-') as name:
            base=Path(name).resolve();assert base.is_relative_to(Path(tempfile.gettempdir()).resolve())
            subprocess.run(['7z','x','-y',str(installer),'-o'+str(base/'outer')],check=True,stdout=subprocess.DEVNULL)
            archives=list((base/'outer').rglob('app-*.7z'));assert len(archives)==1,'Expected one architecture per installer'
            subprocess.run(['7z','x','-y',str(archives[0]),'-o'+str(base/'inner')],check=True,stdout=subprocess.DEVNULL)
            mains=list((base/'inner').rglob('SDA.exe'));assert len(mains)==1
            return verify_payload(mains[0].parent,platform,arch,commit,version)
    else:
        reply=subprocess.check_output(['hdiutil','attach','-nobrowse','-readonly','-plist',str(installer)])
        mounts=[x['mount-point'] for x in plistlib.loads(reply)['system-entities'] if x.get('mount-point')];assert len(mounts)==1
        try: return verify_payload(Path(mounts[0])/'SDA.app',platform,arch,commit,version)
        finally: subprocess.run(['hdiutil','detach',mounts[0]],check=True,stdout=subprocess.DEVNULL)
def main():
    p=argparse.ArgumentParser(description=__doc__);p.add_argument('--platform',choices=['Windows','macOS'],required=True);p.add_argument('--arch',choices=['x64','arm64'],required=True);p.add_argument('--app-dir',type=Path);p.add_argument('--installer',type=Path,required=True);p.add_argument('--evidence-dir',type=Path,default=Path('desktop-artifacts'));p.add_argument('--verify-container',action='store_true');p.add_argument('--from-installer',action='store_true');a=p.parse_args()
    root=Path(os.environ.get('GITHUB_WORKSPACE',Path(__file__).resolve().parents[1]));version=json.loads((root/'apps/desktop/package.json').read_text(encoding='utf-8'))['version'];commit=subprocess.check_output(['git','rev-parse','HEAD'],cwd=root,text=True).strip()
    assert a.installer.name==f'SDA-{version}-{a.platform}-{a.arch}'+('.exe' if a.platform=='Windows' else '.dmg')
    if a.from_installer:files=inspect_container(a.installer.resolve(),a.platform,a.arch,commit,version)
    else:
        assert a.app_dir,'--app-dir required unless inspecting an existing installer'
        files=verify_payload(a.app_dir.resolve(),a.platform,a.arch,commit,version)
        if a.verify_container:assert inspect_container(a.installer.resolve(),a.platform,a.arch,commit,version)==files,'Installer payload differs from verified application'
    record={'schema':'sda.desktop-release','version':1,'appVersion':version,'sourceCommit':commit,'platform':a.platform,'architecture':a.arch,'artifact':{'name':a.installer.name,'bytes':a.installer.stat().st_size,'sha256':sha(a.installer)},'verifiedPayload':files,'installerContentsVerified':a.verify_container or a.from_installer,'packagingVerifierCommit':os.environ.get('GITHUB_WORKFLOW_SHA'),'physicalDeviceVerified':False,'signed':False}
    a.evidence_dir.mkdir(parents=True,exist_ok=True);(a.evidence_dir/f'{a.platform}-{a.arch}-verification.json').write_text(json.dumps(record,indent=2)+'\n');print(json.dumps(record))
if __name__=='__main__':main()
