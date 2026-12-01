"""Check IPA identity/provenance only; never run feature or playback tests."""
from pathlib import Path
import hashlib
import json
import plistlib
import re
import struct
import subprocess
import sys
import zipfile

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
assert build["appleLoudnessOffsetDb"] == 1.5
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
assert build["devicePlaybackTested"] is False
assert build["appVersion"] == config["version"]
assert str(build["appBuildNumber"]) == config["ios"]["buildNumber"]
assert re.fullmatch(r"[a-f0-9]{64}", build["nativeLibrarySha256"])

for name in ("lib.rs", "near_field.rs", "authored.rs", "protocol.rs", "object_mixer.rs",
             "head_motion.rs", "spatial_presentation.rs", "directional.rs", "source_extent.rs", "bus_renderer.rs",
             "spatial.rs", "convolution.rs", "headphone.rs", "render_command.rs", "perceptual_masking.rs", "bed_export.rs"):
    relative = "apps/native-renderer/src/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

for name in ("MotionArtworkBackdrop.swift", "MotionArtworkMask.swift", "SdaMotionArtworkModule.swift", "SdaSystemVolumeModule.swift"):
    relative = "apps/mobile/modules/sda-core/ios/" + name
    assert build["sources"][relative] == hashlib.sha256((root / relative).read_bytes()).hexdigest(), relative

for name in ("IOSPlayer.tsx", "IOSNativeSettings.tsx", "AndroidSettings.tsx", "navigation-preferences.tsx", "SideNavigationDock.tsx", "motion-artwork-header.ts", "PortraitLyricsPager.tsx", "LyricsDisplayControls.tsx", "lyric-karaoke.ts", "AndroidSymbol.tsx", "AndroidGlassSettingsButton.tsx", "use-drag-slider.ts", "use-progress-scrubber.ts", "PlayerVolumeSlider.tsx"):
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
