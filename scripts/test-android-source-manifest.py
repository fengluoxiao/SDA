"""Ensure staged Android sources satisfy the actual package verification contract."""
from pathlib import Path
import hashlib
import importlib.util
import json
import xml.etree.ElementTree as ET
import unittest

ROOT = Path(__file__).resolve().parents[1]

def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / 'scripts' / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module

record = load('android_release_record', 'record-android-release.py')
verify = load('mobile_package_verify', 'verify-mobile-lyrics-package.py')

class AndroidSourceManifestTests(unittest.TestCase):
    def test_manifest_covers_every_required_packaged_source(self):
        names = list(verify.SOURCES + verify.ANDROID_DIFFUSE_FIELD_SOURCES)
        hashes = record.source_hashes(names)
        self.assertEqual(set(names) - hashes.keys(), set(), 'Stage omitted required package sources')
        for name in names:
            self.assertEqual(hashes[name], hashlib.sha256((ROOT / name).read_bytes()).hexdigest())

    def test_android_diffuse_field_boundary_is_required(self):
        required = {
            'apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaModule.kt',
            'apps/mobile/modules/sda-core/android/src/main/java/com/sda/nativebridge/SdaEngine.kt',
            'crates/sda-native/src/jni.rs',
            'apps/native-renderer/src/diffuse_field.rs',
            'apps/native-renderer/src/hrtf.rs',
            'apps/native-renderer/src/direct_renderer.rs',
            'apps/native-renderer/src/listening_profile.rs',
            'apps/native-renderer/src/shared_clarity.rs',
            'apps/native-renderer/assets/shared-clarity/recipe.json',
            'apps/native-renderer/examples/prepare_diffuse_field_filter.rs',
            'scripts/prepare-diffuse-field-filters.mjs',
        }
        packaged = set(verify.SOURCES + verify.ANDROID_DIFFUSE_FIELD_SOURCES)
        self.assertLessEqual(required, packaged)

    def test_headphone_documents_resolve_from_native_activity(self):
        mime = 'application/vnd.sda.headphone'
        config = json.loads((ROOT / 'apps/mobile/app.json').read_text(encoding='utf-8'))['expo']['android']
        expected = {row['scheme'] for rule in config['intentFilters'] for row in rule['data']
                    if row.get('mimeType') == mime}
        self.assertEqual(expected, {'content', 'file'})
        android = '{http://schemas.android.com/apk/res/android}'
        manifest = ET.parse(ROOT / 'apps/mobile/android/app/src/main/AndroidManifest.xml')
        activity = next(a for a in manifest.findall('./application/activity')
                        if a.get(android + 'name') == '.MainActivity')
        handlers = [rule for rule in activity.findall('intent-filter')
                    if any(row.get(android + 'mimeType') == mime for row in rule.findall('data'))]
        self.assertEqual(len(handlers), 1, 'Expo config must also reach the checked-in Android manifest')
        handler = handlers[0]
        self.assertIn('android.intent.action.VIEW', {row.get(android + 'name') for row in handler.findall('action')})
        categories = {row.get(android + 'name') for row in handler.findall('category')}
        self.assertTrue({'android.intent.category.DEFAULT', 'android.intent.category.BROWSABLE'} <= categories)
        self.assertTrue(expected <= {row.get(android + 'scheme') for row in handler.findall('data')})
        # A content provider may expose an opaque URI without a file extension.
        for row in handler.findall('data'):
            self.assertTrue(set(row.attrib) <= {android + 'scheme', android + 'mimeType'})

    def test_unrelated_files_do_not_enter_source_manifest(self):
        self.assertEqual(record.source_hashes(['', 'node_modules/not-a-source.js',
                                             'apps/mobile/assets/not-a-source.png']), {})

if __name__ == '__main__':
    unittest.main()
