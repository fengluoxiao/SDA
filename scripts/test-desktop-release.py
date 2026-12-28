#!/usr/bin/env python3
import importlib.util
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import unittest
spec=importlib.util.spec_from_file_location('desktop_verify',Path(__file__).with_name('verify-desktop-release.py'))
module=importlib.util.module_from_spec(spec);spec.loader.exec_module(module)
class DesktopArchitectureTests(unittest.TestCase):
 def test_windows_architectures_are_distinct(self):
  for cpu,arch in [(0x8664,'x64'),(0xaa64,'arm64')]:
   data=bytearray(512);data[:2]=b'MZ';struct.pack_into('<I',data,0x3c,128);data[128:132]=bytes([80,69,0,0]);struct.pack_into('<H',data,132,cpu)
   self.assertEqual(module.architectures(data),{arch})
 def test_macos_architectures_are_distinct(self):
  for cpu,arch in [(0x1000007,'x64'),(0x100000c,'arm64')]:
   data=bytearray(32);data[:4]=bytes([0xcf,0xfa,0xed,0xfe]);struct.pack_into('<I',data,4,cpu)
   self.assertEqual(module.architectures(data),{arch})
 def test_repo_relative_entrypoint_is_valid(self):
  import json
  pkg=json.loads((Path(__file__).resolve().parents[1]/'apps/desktop/package.json').read_text(encoding='utf-8'))
  module.validate_package_metadata(pkg,pkg['version'])
  module.validate_package_metadata({'version':pkg['version'],'main':'main.cjs'},pkg['version'])
  with self.assertRaises(AssertionError):module.validate_package_metadata({'version':pkg['version'],'main':'other.cjs'},pkg['version'])
 def test_unicode_package_entrypoint(self):
  module.validate_package_metadata({'version':'0.9.3','main':'./main.cjs','description':'房间与头部运动'},'0.9.3')
 def test_installer_requires_current_complete_source_worker(self):
  import tempfile
  with tempfile.TemporaryDirectory(prefix='sda-worker-contract-') as temporary:
   resources=Path(temporary)
   with self.assertRaisesRegex(AssertionError,'worker missing'):module.verify_source_worker(resources)
   worker=resources/'app.asar.unpacked/upmix-export-worker.cjs';worker.parent.mkdir()
   worker.write_text('old stereo worker',encoding='utf-8')
   with self.assertRaisesRegex(AssertionError,'Stale'):module.verify_source_worker(resources)
   worker.write_bytes(b'referenceLoudnessJson source-rate-full-track-reference-v1')
   self.assertEqual(module.verify_source_worker(resources),worker)
 def test_installer_requires_current_unpacked_diffuse_field_script(self):
  root=Path(__file__).resolve().parents[1]
  source=root/'apps/desktop/personal-hrtf-diffuse-field.cjs'
  source_bytes=source.read_bytes();digest=hashlib.sha256(source_bytes).hexdigest()
  with tempfile.TemporaryDirectory(prefix='sda-desktop-dfe-contract-') as temporary:
   resources=Path(temporary)
   asar=resources/'app.asar'
   header={'files':{'personal-hrtf-diffuse-field.cjs':{'size':len(source_bytes),'unpacked':True,'integrity':{'algorithm':'SHA256','hash':digest,'blockSize':4*1024*1024,'blocks':[digest]}}}}
   payload=json.dumps(header,separators=(',',':')).encode()
   asar.write_bytes(struct.pack('<4I',4,0,0,len(payload))+payload)
   helper=resources/'app.asar.unpacked/personal-hrtf-diffuse-field.cjs'
   helper.parent.mkdir()
   helper.write_bytes(source_bytes)
   self.assertEqual(module.verify_desktop_diffuse_field_script(resources,module.asar_header(asar)),helper)
   stale=bytearray(source_bytes);stale[-1]^=1
   helper.write_bytes(stale)
   with self.assertRaisesRegex(AssertionError,'does not match'):
    module.verify_desktop_diffuse_field_script(resources,module.asar_header(asar))
   helper.write_bytes(source_bytes)
   wrong_size={'files':{'personal-hrtf-diffuse-field.cjs':{**header['files']['personal-hrtf-diffuse-field.cjs'],'size':len(source_bytes)+1}}}
   with self.assertRaisesRegex(AssertionError,'size does not match'):
    module.verify_desktop_diffuse_field_script(resources,wrong_size)
   helper.unlink()
   with self.assertRaisesRegex(AssertionError,'missing from app.asar.unpacked'):
    module.verify_desktop_diffuse_field_script(resources,module.asar_header(asar))
   bad={'files':{'personal-hrtf-diffuse-field.cjs':{'size':source.stat().st_size}}}
   with self.assertRaisesRegex(AssertionError,'must be unpacked'):
    module.verify_desktop_diffuse_field_script(resources,bad)
 def test_native_helper_hashes_cover_diffuse_field_helper(self):
  with tempfile.TemporaryDirectory(prefix='sda-helper-contract-') as temporary:
   resources=Path(temporary)
   roles={}
   info={}
   for role,field in (('renderer','sha256'),('room','roomReferenceSha256'),('diffuseField','diffuseFieldHelperSha256')):
    path=resources/(role+'.bin');path.write_bytes(role.encode())
    roles[role]=path;info[field]=hashlib.sha256(path.read_bytes()).hexdigest()
   module.verify_native_helper_hashes(info,roles)
   info['diffuseFieldHelperSha256']='0'*64
   with self.assertRaisesRegex(AssertionError,'diffuseField: native helper hash mismatch'):
    module.verify_native_helper_hashes(info,roles)
 def test_apple_diffuse_field_source_digest_is_recomputed_from_hrir(self):
  root=Path(__file__).resolve().parents[1]
  manifest=json.loads((root/'assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json').read_text(encoding='utf-8'))
  reader=module.directory_reader(root/'assets/hrtf/apple-hrtfhq-v1/hrtf')
  recipe=root/'apps/native-renderer/assets/shared-clarity/recipe.json'
  expected=manifest['processing']['diffuseFieldFilter']['sourceSha256']
  self.assertEqual(module.prepared_hrtf_source_sha256(manifest,reader,recipe),expected)
  module.validate_apple_diffuse_field_filter(manifest,'hrtf',reader,recipe)
  altered=json.loads(json.dumps(manifest))
  altered['processing']['diffuseFieldFilter']['sourceSha256']='0'*64
  with self.assertRaisesRegex(AssertionError,'sourceSha256 does not match'):
   module.validate_apple_diffuse_field_filter(altered,'hrtf',reader,recipe)
  first=manifest['positions'][0]['dry']
  def changed(name):
   data=bytearray(reader(name))
   if name==first:data[-1]^=1
   return bytes(data)
  self.assertNotEqual(module.prepared_hrtf_source_sha256(manifest,changed,recipe),expected)
 def test_invalid_executable_is_rejected(self):
  with self.assertRaises(ValueError):module.architectures(b'not an executable')
if __name__=='__main__':unittest.main()
