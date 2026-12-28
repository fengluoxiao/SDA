"""Portable tests for the iOS package audit's DFE source binding."""
import json
from pathlib import Path
import struct
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
VERIFIER = ROOT / "scripts/verify-ios-device-package.py"
RECIPE = ROOT / "apps/native-renderer/assets/shared-clarity/recipe.json"
EXPECTED_SOURCE_SHA256 = {
    "hrtf": "11b986357d3561a2a93a399ef6204efda36d7988a8ae6c2b970d604324e0de30",
    "hrtf-dense": "b1c14a3d00be1e9225b20ae61614374e511df4303324b195a7e43ebd722ba4ed",
}


def load_verifier_definitions():
    source = VERIFIER.read_text(encoding="utf-8")
    definitions, marker, _ = source.partition("if len(sys.argv) != 2:")
    assert marker, "Could not isolate iOS verifier definitions"
    namespace = {"__name__": "verify_ios_device_package_definitions", "__file__": str(VERIFIER)}
    exec(compile(definitions, str(VERIFIER), "exec"), namespace)
    return namespace


class IOSDevicePackageVerifierTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.verifier = load_verifier_definitions()
        cls.fixtures = {}
        for family in EXPECTED_SOURCE_SHA256:
            directory = ROOT / "assets/hrtf/apple-hrtfhq-v1" / family
            manifest = json.loads((directory / "hrtf-set.json").read_text(encoding="utf-8"))
            cls.fixtures[family] = (directory, manifest)

    def reader(self, family):
        directory, _ = self.fixtures[family]
        return lambda name: (directory / name).read_bytes()

    def test_standard_and_dense_sources_match_platform_independent_v2_digests(self):
        prepared = self.verifier["prepared_hrtf_source_sha256"]
        validate = self.verifier["validate_apple_diffuse_field_filter"]
        for family, expected in EXPECTED_SOURCE_SHA256.items():
            with self.subTest(family=family):
                _, manifest = self.fixtures[family]
                reader = self.reader(family)
                self.assertEqual(prepared(manifest, reader, RECIPE), expected)
                validate(manifest, family, reader, RECIPE)

    def test_missing_recipe_and_tampered_source_hash_are_rejected(self):
        directory, manifest = self.fixtures["hrtf-dense"]
        reader = self.reader("hrtf-dense")
        prepared = self.verifier["prepared_hrtf_source_sha256"]
        validate = self.verifier["validate_apple_diffuse_field_filter"]
        with self.assertRaisesRegex(AssertionError, "shared clarity recipe path is required"):
            prepared(manifest, reader, None)
        with self.assertRaises(FileNotFoundError):
            prepared(manifest, reader, directory / "missing-recipe.json")
        altered = json.loads(json.dumps(manifest))
        altered["processing"]["diffuseFieldFilter"]["sourceSha256"] = "0" * 64
        with self.assertRaisesRegex(AssertionError, "sourceSha256 does not match"):
            validate(altered, "hrtf-dense", reader, RECIPE)

    def test_tampered_hrir_and_recipe_change_the_source_digest(self):
        directory, manifest = self.fixtures["hrtf-dense"]
        reader = self.reader("hrtf-dense")
        prepared = self.verifier["prepared_hrtf_source_sha256"]
        validate = self.verifier["validate_apple_diffuse_field_filter"]
        expected = EXPECTED_SOURCE_SHA256["hrtf-dense"]
        first = manifest["positions"][0]["dry"]

        def changed(name):
            data = bytearray(reader(name))
            if name == first:
                data[-1] ^= 1
            return bytes(data)

        self.assertNotEqual(prepared(manifest, changed, RECIPE), expected)
        with self.assertRaisesRegex(AssertionError, "hash mismatch"):
            validate(manifest, "hrtf-dense", changed, RECIPE)
        with tempfile.TemporaryDirectory(prefix="sda-ios-dfe-recipe-") as temporary:
            tampered = Path(temporary) / "recipe.json"
            tampered.write_bytes(RECIPE.read_bytes() + b" ")
            self.assertNotEqual(prepared(manifest, reader, tampered), expected)

    def test_recipe_line_endings_are_normalized(self):
        _, manifest = self.fixtures["hrtf"]
        reader = self.reader("hrtf")
        prepared = self.verifier["prepared_hrtf_source_sha256"]
        normalized = RECIPE.read_bytes().replace(b"\r\n", b"\n")
        with tempfile.TemporaryDirectory(prefix="sda-ios-dfe-recipe-eol-") as temporary:
            lf = Path(temporary) / "lf.json"
            crlf = Path(temporary) / "crlf.json"
            lf.write_bytes(normalized)
            crlf.write_bytes(normalized.replace(b"\n", b"\r\n"))
            self.assertIn(b"\r\n", crlf.read_bytes())
            lf_digest = prepared(manifest, reader, lf)
            self.assertEqual(prepared(manifest, reader, crlf), lf_digest)
            self.assertEqual(lf_digest, EXPECTED_SOURCE_SHA256["hrtf"])

    def test_diffuse_field_provenance_includes_clarity_runtime_and_recipe(self):
        required = self.verifier["required_diffuse_field_sources"]
        clarity_sources = {
            "apps/native-renderer/src/shared_clarity.rs",
            "apps/native-renderer/assets/shared-clarity/recipe.json",
        }
        self.assertLessEqual(clarity_sources, required)
        for relative in required:
            self.assertTrue((ROOT / relative).is_file(), relative)

    def test_non_clarity_source_digest_keeps_v1_format(self):
        raw = struct.pack("<2f", 1.0, -1.0)
        manifest = {
            "positions": [{"azimuth": 0, "elevation": 0, "dry": "direction.f32", "wet": "direction.f32"}]
        }
        self.assertEqual(
            self.verifier["prepared_hrtf_source_sha256"](manifest, lambda _: raw, None),
            "616346416ed4287fff36990da5ed6e918cd53e0fc261cdaac6c584d670ad35dc",
        )


if __name__ == "__main__":
    unittest.main()
