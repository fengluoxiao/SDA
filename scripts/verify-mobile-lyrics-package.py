"""Verify lyrics UI in the actual packaged Hermes bundle, without audio/device claims."""
from pathlib import Path
import hashlib, json, plistlib, subprocess, sys, zipfile
ROOT = Path(__file__).resolve().parents[1]
SOURCES = ['apps/mobile/src/' + name for name in [
    'PortraitLyricsPager.tsx', 'mobile-lyrics.ts', 'embedded-lyrics.ts', 'lyric-files.ts',
    'use-lyrics-follow.ts', 'use-lyrics-swipe.ts', 'use-track-lyrics.ts',
    'RemotePlayer.tsx', 'IOSPlayer.tsx', 'PlatformPlayerTabs.tsx',
    'KaraokeText.tsx', 'lyric-karaoke.ts', 'TabletLandscapePlayer.tsx', 'tablet-player-layout.ts',
    'PhoneLandscapeBlur.tsx', 'phone-landscape-blur-model.ts', 'IOSUIKitTabs.tsx', 'IOSSystemTabs.tsx',
    'ios-platform-version.ts', 'IOSMetadataSheet.tsx', 'IOSNativeSettings.tsx', 'IOSMiniPlayerBackdrop.tsx', 'SideNavigationRail.tsx', 'IOSVerticalTabBar.tsx',
    'mobile-object-activity.ts', 'cardboard-config.ts', 'cardboard-renderer.ts', 'cardboard-pose.ts', 'cardboard-session.ts', 'use-cardboard-session.ts', 'CardboardControls.tsx', 'ChannelSpeakers.tsx', 'MobileSceneCamera.tsx', 'scene-camera-input.ts', 'BatchedSpaceObjects.tsx', 'scene-motion.ts', 'scene-display.ts', 'SpaceVisualPage.tsx', 'ImmersiveSpaceScene.tsx', 'space-visual-model.ts', 'MobileObjectScene.tsx', 'navigation-preferences.tsx']]
SOURCES += ['assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json','assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json','apps/native-renderer/src/shared_depth.rs','apps/native-renderer/src/reference_room.rs', 'apps/native-renderer/src/live_spatial_cues.rs', 'apps/native-renderer/src/convolution.rs', 'apps/native-renderer/assets/genelec-reference/manifest.json', 'apps/native-renderer/assets/genelec-reference/coefficients.f32', 'apps/native-renderer/assets/genelec-reference/8351b-directivity.json.gz', 'apps/native-renderer/assets/genelec-reference/NOTICE.md', 'scripts/build-genelec-reference.py']
MARKERS = [b'portrait-lyrics-page', b'lyrics-scroll', b'lyric-backing-', b'landscape-lyrics-page', b'lyrics-track-header',
           b'tablet-landscape-lyrics', b'lyric-word-fill', b'lyric-held-note-glow', b'lyric-romanization-', b'immersive-space-page', b'space-scene-viewport', b'space-fullscreen-button', b'space120Fps', b'instancePosition', b'space-listener-view', b'channel-speaker-models', b'showChannelSpeakers', b'cardboard-vr-controls', b'cardboard-calibration-panel', b'space-object-dots', b'space-object-glows']
SOURCES += ['apps/mobile/modules/sda-core/ios/SceneDisplayPolicy.swift',
            'apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SceneDisplayPolicy.kt']
MARKERS += [b'SDA Spatial', b'space-glass-fullscreen']
SOURCES += ['apps/mobile/rendering-presets.json', 'apps/mobile/ios-experiments/active.json']
SOURCES += ['apps/mobile/src/retired-ai-cleanup.ts','apps/mobile/src/scene-frame-guard.ts','apps/mobile/src/SpaceFullscreenButton.tsx','apps/mobile/src/AndroidGlassSettingsButton.tsx','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt']
SOURCES += ['apps/native-renderer/src/auxiliary_balance.rs','apps/native-renderer/src/directional_detail.rs','apps/native-renderer/src/true_peak_guard.rs']
SOURCES += [
    'apps/native-renderer/src/diffuse_field.rs',
    'apps/native-renderer/src/direct_renderer.rs',
    'apps/native-renderer/src/hrtf.rs',
    'apps/native-renderer/src/triangle_support.rs',
    'apps/native-renderer/src/live_spatial_cues.rs',
    'apps/native-renderer/src/listening_profile.rs',
    'apps/native-renderer/src/object_mixer.rs',
    'apps/native-renderer/src/shared_clarity.rs',
    'apps/native-renderer/assets/shared-clarity/recipe.json',
    'apps/native-renderer/examples/prepare_diffuse_field_filter.rs',
    'scripts/prepare-diffuse-field-filters.mjs',
    'scripts/build-shared-hrtfhq.py',
    'scripts/stage-shared-render-experiment.mjs',
    'apps/mobile/src/listening-profile.ts',
    'apps/mobile/src/listening-calibration.ts',
    'crates/sda-native/src/lib.rs',
]
ANDROID_DIFFUSE_FIELD_SOURCES = [
    'apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaModule.kt',
    'apps/mobile/modules/sda-core/android/src/main/java/com/sda/nativebridge/SdaEngine.kt',
    'crates/sda-native/src/jni.rs',
]
IOS_DIFFUSE_FIELD_SOURCES = [
    'apps/mobile/modules/sda-core/ios/PersonalHrtfStore.swift',
    'apps/mobile/modules/sda-core/ios/PersonalHrtfTriangleSupport.swift',
    'apps/mobile/modules/sda-core/ios/PersonalHrtfResponseBuilder.swift',
    'apps/mobile/modules/sda-core/ios/SdaPlayer.swift',
    'apps/mobile/modules/sda-core/ios/SdaBridge.h',
    'crates/sda-native/src/ios.rs',
]
IOS_GLASS_MARKERS = [b'space-fullscreen-controller', b'metadata-done-native-label', b'native-mini-player-content', b'mini-player-liquid-glass-backdrop']
def main():
    platform, output = sys.argv[1], Path(sys.argv[2])
    assert platform in ['Android', 'iOS']
    config = json.loads((ROOT / 'apps/mobile/app.json').read_text(encoding='utf-8'))['expo']
    packages = list(output.glob('*.apk' if platform == 'Android' else '*.ipa'))
    assert len(packages) == 1, 'Expected exactly one mobile installer'
    package = packages[0]
    sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], cwd=ROOT, encoding='utf-8').strip()
    info = json.loads((output / 'build-info.json').read_text(encoding='utf-8'))
    assert info['sourceCommit'] == sha
    import re
    renderer = (ROOT / 'apps/native-renderer/src/lib.rs').read_text(encoding='utf-8')
    algorithm = re.search(r'pub const SPATIAL_BALANCE_ALGORITHM\s*:\s*&str\s*=\s*"([^"]+)"', renderer)
    assert algorithm and info['spatialBalanceAlgorithm'] == algorithm.group(1), 'Stale spatial balance implementation in installer metadata'

    assert info['sdaSpatialIntegratedReference'] is True
    assert info['referenceMonitorAlgorithm'] == 'genelec8351b-reference-room-v1'
    assert info['referenceMonitorUsesSongCache'] is False
    hashes = info['sourceHashes' if platform == 'Android' else 'sources']
    verified_sources = SOURCES + (IOS_DIFFUSE_FIELD_SOURCES + ['apps/head-tracking-helper/src/orientation.rs', 'apps/mobile/modules/sda-core/ios/HeadphoneTracking.swift'] if platform == 'iOS' else ANDROID_DIFFUSE_FIELD_SOURCES)
    for name in verified_sources:
        assert hashes[name] == hashlib.sha256((ROOT / name).read_bytes()).hexdigest(), name
    if platform == 'Android': assert info['androidVersionCode'] == config['android']['versionCode']
    else: assert str(info['appBuildNumber']) == str(config['ios']['buildNumber'])
    markers = MARKERS + (IOS_GLASS_MARKERS if platform == 'iOS' else [])
    with zipfile.ZipFile(package) as archive:
        if platform == 'iOS':
            plists = [name for name in archive.namelist() if name.startswith('Payload/') and name.count('/') == 2 and name.endswith('/Info.plist')]
            assert len(plists) == 1, 'Missing app Info.plist'
            plist = plistlib.loads(archive.read(plists[0]))
            assert plist.get('UIViewControllerBasedStatusBarAppearance') is True, 'Fullscreen must use the native screen controller'
            assert plist.get('CADisableMinimumFrameDurationOnPhone') is True, 'Native ProMotion opt-in missing'
            assert info.get('fullscreenStatusBarPolicy') == 'native-screen-controller-v1'
        bundles = [name for name in archive.namelist() if name == 'assets/index.android.bundle' or name.startswith('Payload/') and name.endswith('.app/main.jsbundle')]
        assert len(bundles) == 1, 'Missing packaged JavaScript bundle'
        bundle = archive.read(bundles[0])
        for marker in markers: assert marker in bundle or marker.decode().encode('utf-16-le') in bundle, 'Missing mobile UI: ' + marker.decode()
        for marker in ['preview://artwork/', 'expo-artwork-preview-', 'mock://', 'genelec-8351b-reference', '8351B 参考监听室', 'ai-scene-settings-link', 'ai-scene-generate', 'folia-local-visualizer', '/chat/completions']:
            assert marker.encode() not in bundle and marker.encode('utf-16-le') not in bundle, 'Removed feature or development fixture shipped: ' + marker
    result = {'platform': platform, 'version': config['version'], 'build': config['android']['versionCode'] if platform == 'Android' else config['ios']['buildNumber'],
              'sourceCommit': sha, 'file': package.name, 'bytes': package.stat().st_size, 'sha256': hashlib.sha256(package.read_bytes()).hexdigest(),
              'bundleEntry': bundles[0], 'bundleSha256': hashlib.sha256(bundle).hexdigest(), 'lyricsUiMarkers': [m.decode() for m in markers],
              'sourceFilesVerified': verified_sources, 'developmentFixturesExcluded': True, 'physicalDeviceVerified': False}
    (output / 'lyrics-package-verification.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
    print(json.dumps(result, indent=2))
if __name__ == '__main__': main()
