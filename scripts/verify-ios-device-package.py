"""Check IPA identity/provenance only; never run feature or playback tests."""
from pathlib import Path
import hashlib
import json
import math
import plistlib
import re
import struct
import subprocess
import sys
import zipfile

DIFFUSE_FIELD_METHOD = "sda-hdf-dtf-v2"
DIFFUSE_FIELD_TAPS = 257
HRTF_SOURCE_DOMAIN_V1 = b"sda-hrtf-dfe-source-v1\0"
HRTF_SOURCE_DOMAIN_V2 = b"sda-hrtf-dfe-source-v2\0"
SHARED_CLARITY_SOURCE_MARKER = b"Shared HRTFHQ clarity profile v1\0"
required_diffuse_field_sources = {
    "apps/native-renderer/src/diffuse_field.rs",
    "apps/native-renderer/src/direct_renderer.rs",
    "apps/native-renderer/src/hrtf.rs",
    "apps/native-renderer/src/triangle_support.rs",
    "apps/native-renderer/src/live_spatial_cues.rs",
    "apps/native-renderer/src/listening_profile.rs",
    "apps/native-renderer/src/object_mixer.rs",
    "apps/native-renderer/src/shared_clarity.rs",
    "apps/native-renderer/assets/shared-clarity/recipe.json",
    "apps/native-renderer/examples/prepare_diffuse_field_filter.rs",
    "scripts/prepare-diffuse-field-filters.mjs",
    "scripts/build-shared-hrtfhq.py",
    "scripts/stage-shared-render-experiment.mjs",
    "apps/mobile/modules/sda-core/ios/PersonalHrtfStore.swift",
    "apps/mobile/modules/sda-core/ios/PersonalHrtfTriangleSupport.swift",
    "apps/mobile/modules/sda-core/ios/PersonalHrtfResponseBuilder.swift",
    "apps/mobile/modules/sda-core/ios/SdaPlayer.swift",
    "apps/mobile/modules/sda-core/ios/SdaBridge.h",
    "crates/sda-native/src/lib.rs",
    "crates/sda-native/src/ios.rs",
    "apps/mobile/src/listening-profile.ts",
    "apps/mobile/src/listening-calibration.ts",
}

def _safe_asset_name(value, label):
    assert isinstance(value, str) and value and Path(value).name == value and all(separator not in value for separator in ("\\", "/", ":", "\0")) and value not in (".", ".."), f"{label}: unsafe asset path"

def prepared_hrtf_source_sha256(manifest, read_file, recipe_path):
    positions = manifest.get("positions")
    assert isinstance(positions, list) and positions, "HRTF manifest has no positions"
    clarity = manifest.get("sharedClarityVersion") == 1
    assert not clarity or recipe_path is not None, "shared clarity recipe path is required"
    digest = hashlib.sha256()
    if clarity:
        sample_rate = manifest.get("sampleRate")
        assert type(sample_rate) is int and sample_rate > 0, "invalid HRTF sampleRate"
        digest.update(HRTF_SOURCE_DOMAIN_V2)
        digest.update(SHARED_CLARITY_SOURCE_MARKER)
        recipe = Path(recipe_path).read_bytes().replace(b"\r\n", b"\n")
        digest.update(hashlib.sha256(recipe).digest())
        digest.update(struct.pack("<I", sample_rate))
    else:
        digest.update(HRTF_SOURCE_DOMAIN_V1)
    digest.update(struct.pack("<Q", len(positions)))
    for position in positions:
        azimuth, elevation = position.get("azimuth"), position.get("elevation")
        assert isinstance(azimuth, (int, float)) and not isinstance(azimuth, bool) and math.isfinite(azimuth), "invalid HRTF azimuth"
        assert isinstance(elevation, (int, float)) and not isinstance(elevation, bool) and math.isfinite(elevation), "invalid HRTF elevation"
        dry_name, wet_name = position.get("dry"), position.get("wet")
        _safe_asset_name(dry_name, "dry HRTF")
        _safe_asset_name(wet_name, "wet HRTF")
        raw_dry, raw_wet = read_file(dry_name), read_file(wet_name)
        assert len(raw_dry) >= 8 and len(raw_dry) % 8 == 0, f"{dry_name}: invalid packed stereo HRIR"
        assert len(raw_wet) >= 8 and len(raw_wet) % 8 == 0, f"{wet_name}: invalid packed stereo HRIR"
        if clarity:
            if manifest.get("measuredResponseVersion") is not None:
                assert len(raw_dry) == 4096 and raw_wet == raw_dry, "Invalid measured response samples"
        digest.update(struct.pack("<dd", float(azimuth), float(elevation)))
        for raw in (raw_dry, raw_wet):
            digest.update(struct.pack("<Q", len(raw) // 4))
            digest.update(raw)
    return digest.hexdigest()

def diffuse_field_ear_bytes(values, label):
    assert isinstance(values, list) and len(values) == DIFFUSE_FIELD_TAPS, f"{label}: expected {DIFFUSE_FIELD_TAPS} taps"
    packed = bytearray()
    for index, value in enumerate(values):
        assert isinstance(value, (int, float)) and not isinstance(value, bool), f"{label}: coefficient {index} is not numeric"
        try:
            encoded = struct.pack("<f", float(value))
        except (OverflowError, struct.error) as error:
            raise AssertionError(f"{label}: coefficient {index} is outside finite f32") from error
        assert math.isfinite(struct.unpack("<f", encoded)[0]), f"{label}: coefficient {index} is not finite"
        packed.extend(encoded)
    return bytes(packed)

def validate_apple_diffuse_field_filter(manifest, label, read_file, recipe_path):
    processing = manifest.get("processing")
    field = processing.get("diffuseField") if isinstance(processing, dict) else None
    filter_data = processing.get("diffuseFieldFilter") if isinstance(processing, dict) else None
    assert isinstance(field, dict), f"{label}: missing diffuseField metadata"
    assert field.get("state") == "unverified", f"{label}: diffuseField state must be unverified"
    assert field.get("preparation") == DIFFUSE_FIELD_METHOD, f"{label}: diffuseField preparation mismatch"
    assert field.get("method") == DIFFUSE_FIELD_METHOD, f"{label}: diffuseField method mismatch"
    assert field.get("perEar") is True, f"{label}: diffuseField must be per-ear"
    assert isinstance(filter_data, dict), f"{label}: missing diffuseFieldFilter"
    assert type(filter_data.get("schemaVersion")) is int and filter_data["schemaVersion"] == 1, f"{label}: unsupported filter schemaVersion"
    assert filter_data.get("method") == DIFFUSE_FIELD_METHOD, f"{label}: filter method mismatch"
    assert type(manifest.get("sampleRate")) is int and manifest["sampleRate"] == 48000, f"{label}: HRTF sampleRate mismatch"
    assert type(filter_data.get("sampleRate")) is int and filter_data["sampleRate"] == 48000, f"{label}: filter sampleRate mismatch"
    assert type(filter_data.get("taps")) is int and filter_data["taps"] == DIFFUSE_FIELD_TAPS, f"{label}: filter taps mismatch"
    for key in ("sourceSha256", "filterSha256"):
        value = filter_data.get(key)
        assert isinstance(value, str) and re.fullmatch(r"[a-f0-9]{64}", value), f"{label}: invalid {key}"
    coefficients = (diffuse_field_ear_bytes(filter_data.get("left"), f"{label} left")
                    + diffuse_field_ear_bytes(filter_data.get("right"), f"{label} right"))
    expected = hashlib.sha256(DIFFUSE_FIELD_METHOD.encode("ascii") + b"\0" + coefficients).hexdigest()
    assert filter_data["filterSha256"] == expected, f"{label}: filterSha256 does not match coefficients"
    for position in manifest.get("positions", []):
        for kind in ("dry", "wet"):
            name = position.get(kind)
            _safe_asset_name(name, f"{label} {kind}")
            expected_asset = position.get("assets", {}).get(kind, {}).get("sha256")
            assert isinstance(expected_asset, str) and hashlib.sha256(read_file(name)).hexdigest() == expected_asset, f"{label}: {name} hash mismatch"
    actual_source = prepared_hrtf_source_sha256(manifest, read_file, recipe_path)
    assert filter_data["sourceSha256"] == actual_source, f"{label}: sourceSha256 does not match the HRIR samples"

if len(sys.argv) != 2:
    raise SystemExit("usage: verify-ios-device-package.py PACKAGE.ipa")

root = Path(__file__).resolve().parents[1]
ipa = Path(sys.argv[1])
config = json.loads((root / "apps/mobile/app.json").read_text(encoding="utf-8"))["expo"]
build = json.loads((ipa.parent / "build-info.json").read_text(encoding="utf-8"))
source = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()
assert re.fullmatch(r"[a-f0-9]{40}", source)
assert build["sourceCommit"] == build["sourceCheckoutCommit"] == source
assert build["packagingMode"] == "device-package-only"
assert build["testsExecuted"] is False
assert build["playerSliderInteractionPolicy"] == "relative-drag-only-v1"
assert build["lyricParserPolicy"] == "accompanist-core-0.5.1-and-sda-ttml-v1"
assert build["lyricOnlineLookupPolicy"] == "bounded-content-verified-cross-language-v3"
assert build["lyricIdentityPolicy"] == "original-and-authored-romaji-local-proof-v1"
assert build["lyricMetadataTagsPolicy"] == "explicit-lyrics-tags-v1"
assert build["lyricOnlineStartupPolicy"] == "file-open-parallel-content-hash-v1"
assert build["lyricOnlineSchedulingPolicy"] == "parallel-verified-providers-and-proof-v1"
assert build["appleLoudnessOffsetDb"] == 0
assert build["appleLoudnessTargetLufs"] == -14
assert build["appleLoudnessPolicy"] == "fixed-per-track-sound-check-v1"
assert build["appleLoudnessAttenuationOnly"] is True
assert build["appleLoudnessMetadataFixedBeforePCM"] is True
assert build["programmeOutputMakeupDb"] == 1.8
assert build["onlineLyricsDefaultEnabled"] is True
assert build["onlineLyricsPersistentCache"] is False
assert build["motionArtworkBackdropColorPolicy"] == "source-color-blur-v1"
assert build["motionArtworkPlaybackPolicy"] == "native-forward-loop-v1"
assert build["motionArtworkFeatherPolicy"] == "owned-render-layer-v1"
assert build["motionArtworkHeaderPolicy"] == "portrait-track-head-v2"
assert build["motionArtworkHideHeaderDefault"] is False
assert build["lyricWhitespacePolicy"] == "untimed-span-spaces-v1"
assert build["lyricDisplayControlsPolicy"] == "independent-annotations-v1"
assert build["lyricControlsAppearancePolicy"] == "native-settings-glass-v1"
assert build["lyricRomanizationIcon"] == "text.bubble"
assert build["lyricControlsIconSize"] == 16
assert build["lyricControlsButtonSize"] == 44
assert build["lyricRomanizationDefaultEnabled"] is True
assert build["lyricTranslationDefaultEnabled"] is True
assert build["spatialPresentationAlgorithm"] == "microturn-precedence-envelopment-v1"
assert build["spatialPresentationPersistentAudioCache"] is False
assert build["nativeDispatchStackRegression"]["passed"] is False
assert build["nativeDispatchStackRegression"]["executed"] is False
assert build["devicePlaybackTested"] is False
assert build["appVersion"] == config["version"]
assert str(build["appBuildNumber"]) == config["ios"]["buildNumber"]
assert re.fullmatch(r"[a-f0-9]{64}", build["nativeLibrarySha256"])
assert required_diffuse_field_sources <= set(build["sources"]), (
    "Diffuse-field provenance inputs missing: "
    + ", ".join(sorted(required_diffuse_field_sources - set(build["sources"])))
)

for name in ("lib.rs", "near_field.rs", "authored.rs", "protocol.rs", "object_mixer.rs",
             "head_motion.rs", "spatial_presentation.rs", "directional.rs", "triangle_support.rs", "source_extent.rs", "bus_renderer.rs",
             "spatial.rs", "convolution.rs", "headphone.rs", "render_command.rs", "perceptual_masking.rs", "bed_export.rs"):
    relative = "apps/native-renderer/src/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

for name in ("MotionArtworkBackdrop.swift", "MotionArtworkMask.swift", "SdaMotionArtworkModule.swift", "SdaSystemVolumeModule.swift"):
    relative = "apps/mobile/modules/sda-core/ios/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

for name in ("IOSPlayer.tsx", "IOSNativeSettings.tsx", "settings-tabs.ts", "AndroidSettings.tsx", "AndroidChrome.tsx", "navigation-preferences.tsx", "SideNavigationDock.tsx", "motion-artwork-header.ts", "PortraitLyricsPager.tsx", "LyricsDisplayControls.tsx", "lyric-karaoke.ts", "AndroidSymbol.tsx", "AndroidGlassSettingsButton.tsx", "use-drag-slider.ts", "use-progress-scrubber.ts", "PlayerVolumeSlider.tsx"):
    relative = "apps/mobile/src/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

for name in ("accompanist-lyrics.ts", "mobile-lyrics.ts", "lyric-files.ts", "use-track-lyrics.ts",
             "online-lyrics.ts", "lyric-identity.ts", "qrc-lyrics.ts", "current-track-lyrics.tsx", "file-open-lyrics.ts", "lyric-document-selection.ts", "vendor/music-lib/qrc-des.js", "vendor/music-lib/LICENSE.txt", "vendor/music-lib/NOTICE.md", "vendor/music-lib/FFLATE-LICENSE.txt",
             "vendor/accompanist-lyrics-core/index.js", "vendor/accompanist-lyrics-core/provenance.json",
             "vendor/accompanist-lyrics-core/LICENSE.txt", "vendor/accompanist-lyrics-core/NOTICE.md"):
    relative = "apps/mobile/src/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

identity_root = root / "apps/mobile/src/vendor/lyric-identity"
identity_provenance = json.loads((identity_root / "provenance.json").read_text(encoding="utf-8"))
for name, digest in identity_provenance["generated"].items():
    assert hashlib.sha256((identity_root / name).read_bytes()).hexdigest() == digest, name
    assert build["sources"]["apps/mobile/src/vendor/lyric-identity/" + name] == digest, name
assert identity_provenance["inputSha256"] == hashlib.sha256((root / "scripts/lyric-identity-entry.mjs").read_bytes()).hexdigest()

root_resolved = root.resolve()
for relative, digest in build["sources"].items():
    assert isinstance(relative, str) and relative and not Path(relative).is_absolute(), relative
    source_path = (root / relative).resolve()
    assert source_path.is_relative_to(root_resolved) and source_path.is_file(), relative
    assert hashlib.sha256(source_path.read_bytes()).hexdigest() == digest, relative

with zipfile.ZipFile(ipa) as archive:
    prefix = "Payload/SDA.app/"
    info = plistlib.loads(archive.read(prefix + "Info.plist"))
    assert info["CFBundleSupportedPlatforms"] == ["iPhoneOS"]
    assert info["CFBundleIdentifier"] == config["ios"]["bundleIdentifier"]
    assert info["CFBundleShortVersionString"] == config["version"]
    assert str(info["CFBundleVersion"]) == config["ios"]["buildNumber"]
    assert info["MinimumOSVersion"] == "16.4"
    runtime = archive.read(prefix + info["CFBundleExecutable"])
    assert struct.unpack("<II", runtime[:8]) == (0xFEEDFACF, 0x0100000C), "Expected arm64 Mach-O"
    assert source.encode("ascii") in runtime, "Native executable does not embed the selected source commit"
    assert b"sda.motion-artwork.content" in runtime, "Owned video rendering layer is missing"
    assert b"sda.player-volume.drag-only" in runtime, "Drag-only system volume control is missing"
    assert archive.getinfo(prefix + "main.jsbundle").file_size > 0
    assert b"parseAccompanistLyrics" in archive.read(prefix + "main.jsbundle"), "Compiled upstream lyric parser is missing"
    assert b"music.musichallSong.PlayLyricInfo" in archive.read(prefix + "main.jsbundle"), "Online word-lyric lookup is missing"
    assert b"onWordsReady" in archive.read(prefix + "main.jsbundle"), "Progressive word-lyric delivery is missing"
    assert b"fileOpenLyrics" in archive.read(prefix + "main.jsbundle"), "File-open lyric preparation is missing"
    for name in ("LICENSE.txt", "NOTICE.md", "provenance.json"):
        matches = [path for path in archive.namelist() if path.endswith("/accompanist-lyrics-core/" + name)]
        assert matches, "Missing installed lyric parser notice: " + name
        assert any(archive.read(path) == (root / "apps/mobile/src/vendor/accompanist-lyrics-core" / name).read_bytes() for path in matches), name
    for name in ("LICENSE.txt", "NOTICE.md", "FFLATE-LICENSE.txt"):
        matches = [path for path in archive.namelist() if path.endswith("/music-lib/" + name)]
        assert matches and any(archive.read(path) == (root / "apps/mobile/src/vendor/music-lib" / name).read_bytes() for path in matches), name
    for name in ("NOTICE.md", "provenance.json", "WANAKANA-LICENSE.txt", "OPENCC-LICENSE.txt", "OPENCC-DATA-LICENSE.txt", "PINYIN-LICENSE.txt", "THIRD_PARTY_LICENSES.md"):
        matches = [path for path in archive.namelist() if path.endswith("/lyric-identity/" + name)]
        assert matches and any(archive.read(path) == (identity_root / name).read_bytes() for path in matches), name
    for family in ("hrtf-dense", "hrtf"):
        manifest_path = prefix + "SdaCoreAssets.bundle/hrtf-restored/" + family + "/hrtf-set.json"
        manifest = json.loads(archive.read(manifest_path))
        assert manifest.get("subjectId") == "apple-public-hrtfhq", f"{family}: expected Apple measured HRTF manifest"
        packaged_assets = {}
        def read_packaged_asset(name, family=family):
            _safe_asset_name(name, f"{family} HRTF asset")
            if name not in packaged_assets:
                packaged_assets[name] = archive.read(prefix + "SdaCoreAssets.bundle/hrtf-restored/" + family + "/" + name)
            return packaged_assets[name]
        validate_apple_diffuse_field_filter(
            manifest,
            family,
            read_packaged_asset,
            root / "apps/native-renderer/assets/shared-clarity/recipe.json",
        )

report = {
    "ipa": ipa.name,
    "sha256": hashlib.sha256(ipa.read_bytes()).hexdigest(),
    "version": build["appVersion"],
    "buildNumber": build["appBuildNumber"],
    "sourceCommit": source,
    "nativeSourceCommitEmbedded": True,
    "architecture": "arm64",
    "packageOnly": True,
    "testsExecuted": False,
    "physicalDeviceTested": False,
}
(ipa.parent / "device-package-audit.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
print(json.dumps(report, indent=2))
