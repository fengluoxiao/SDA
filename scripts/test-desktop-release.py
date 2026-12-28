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
 def test_installer_requires_current_unpacked_personal_modules(self):
  root=Path(__file__).resolve().parents[1]
  names=('personal-hrtf-grid.cjs','personal-hrtf-recommend.cjs')
  with tempfile.TemporaryDirectory(prefix='sda-desktop-personal-contract-') as temporary:
   resources=Path(temporary);entries={};bytes_by_name={}
   for name in names:
    content=(root/'apps/desktop'/name).read_bytes();digest=hashlib.sha256(content).hexdigest()
    bytes_by_name[name]=content
    entries[name]={'size':len(content),'unpacked':True,'integrity':{'algorithm':'SHA256','hash':digest,'blockSize':4*1024*1024,'blocks':[digest]}}
   header={'files':entries};asar=resources/'app.asar'
   payload=json.dumps(header,separators=(',',':')).encode()
   asar.write_bytes(struct.pack('<4I',4,0,0,len(payload))+payload)
   unpacked=resources/'app.asar.unpacked';unpacked.mkdir()
   for name,content in bytes_by_name.items():
    helper=unpacked/name;helper.write_bytes(content)
    self.assertEqual(module.verify_desktop_unpacked_module(resources,module.asar_header(asar),name),helper)
   (unpacked/names[1]).unlink()
   with self.assertRaisesRegex(AssertionError,'personal-hrtf-recommend.cjs missing from app.asar.unpacked'):
    module.verify_desktop_unpacked_module(resources,module.asar_header(asar),names[1])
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
 def test_apple_diffuse_field_source_digest_uses_platform_independent_v2(self):
  root=Path(__file__).resolve().parents[1]
  recipe=root/'apps/native-renderer/assets/shared-clarity/recipe.json'
  expected={
   'hrtf':'11b986357d3561a2a93a399ef6204efda36d7988a8ae6c2b970d604324e0de30',
   'hrtf-dense':'b1c14a3d00be1e9225b20ae61614374e511df4303324b195a7e43ebd722ba4ed',
  }
  for family,digest in expected.items():
   with self.subTest(family=family):
    directory=root/'assets/hrtf/apple-hrtfhq-v1'/family
    manifest=json.loads((directory/'hrtf-set.json').read_text(encoding='utf-8'))
    reader=module.directory_reader(directory)
    self.assertEqual(module.prepared_hrtf_source_sha256(manifest,reader,recipe),digest)
    module.validate_apple_diffuse_field_filter(manifest,family,reader,recipe)
 def test_apple_diffuse_field_source_digest_rejects_missing_or_tampered_inputs(self):
  root=Path(__file__).resolve().parents[1]
  directory=root/'assets/hrtf/apple-hrtfhq-v1/hrtf-dense'
  manifest=json.loads((directory/'hrtf-set.json').read_text(encoding='utf-8'))
  reader=module.directory_reader(directory)
  recipe=root/'apps/native-renderer/assets/shared-clarity/recipe.json'
  expected=manifest['processing']['diffuseFieldFilter']['sourceSha256']
  with self.assertRaisesRegex(AssertionError,'shared clarity recipe path is required'):
   module.prepared_hrtf_source_sha256(manifest,reader,None)
  with self.assertRaises(FileNotFoundError):
   module.prepared_hrtf_source_sha256(manifest,reader,directory/'missing-recipe.json')
  altered=json.loads(json.dumps(manifest))
  altered['processing']['diffuseFieldFilter']['sourceSha256']='0'*64
  with self.assertRaisesRegex(AssertionError,'sourceSha256 does not match'):
   module.validate_apple_diffuse_field_filter(altered,'hrtf-dense',reader,recipe)
  first=manifest['positions'][0]['dry']
  def changed(name):
   data=bytearray(reader(name))
   if name==first:data[-1]^=1
   return bytes(data)
  self.assertNotEqual(module.prepared_hrtf_source_sha256(manifest,changed,recipe),expected)
  with self.assertRaisesRegex(AssertionError,'hash mismatch'):
   module.validate_apple_diffuse_field_filter(manifest,'hrtf-dense',changed,recipe)
  with tempfile.TemporaryDirectory(prefix='sda-dfe-recipe-') as temporary:
   tampered=Path(temporary)/'recipe.json'
   tampered.write_bytes(recipe.read_bytes()+b' ')
   self.assertNotEqual(module.prepared_hrtf_source_sha256(manifest,reader,tampered),expected)
 def test_shared_clarity_recipe_line_endings_are_normalized(self):
  root=Path(__file__).resolve().parents[1]
  directory=root/'assets/hrtf/apple-hrtfhq-v1/hrtf'
  manifest=json.loads((directory/'hrtf-set.json').read_text(encoding='utf-8'))
  reader=module.directory_reader(directory)
  recipe=root/'apps/native-renderer/assets/shared-clarity/recipe.json'
  normalized=recipe.read_bytes().replace(b'\r\n',b'\n')
  with tempfile.TemporaryDirectory(prefix='sda-dfe-recipe-eol-') as temporary:
   lf=Path(temporary)/'lf.json';lf.write_bytes(normalized)
   crlf=Path(temporary)/'crlf.json';crlf.write_bytes(normalized.replace(b'\n',b'\r\n'))
   self.assertIn(b'\r\n',crlf.read_bytes())
   lf_digest=module.prepared_hrtf_source_sha256(manifest,reader,lf)
   crlf_digest=module.prepared_hrtf_source_sha256(manifest,reader,crlf)
   self.assertEqual(lf_digest,crlf_digest)
   self.assertEqual(lf_digest,manifest['processing']['diffuseFieldFilter']['sourceSha256'])
 def test_non_clarity_source_digest_keeps_v1_format(self):
  raw=struct.pack('<2f',1.0,-1.0)
  manifest={'positions':[{'azimuth':0,'elevation':0,'dry':'direction.f32','wet':'direction.f32'}]}
  self.assertEqual(
   module.prepared_hrtf_source_sha256(manifest,lambda _:raw),
   '616346416ed4287fff36990da5ed6e918cd53e0fc261cdaac6c584d670ad35dc',
  )
 def test_invalid_executable_is_rejected(self):
  with self.assertRaises(ValueError):module.architectures(b'not an executable')
if __name__=='__main__':unittest.main()
