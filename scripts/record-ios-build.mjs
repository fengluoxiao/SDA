// Record package provenance; does not execute decoders or tests.
import {createHash} from 'node:crypto';
import {readFileSync,writeFileSync,mkdirSync,createReadStream,existsSync} from 'node:fs';
import {resolve,join} from 'node:path';
import {execFileSync} from 'node:child_process';
import {fileURLToPath} from 'node:url';
import {createRequire} from 'node:module';
const root=resolve(fileURLToPath(new URL('..',import.meta.url)));
const checkInputsOnly=process.argv.includes('--check-inputs');
const output=resolve(checkInputsOnly?'ios-artifacts':process.argv[2]??'ios-artifacts');mkdirSync(output,{recursive:true});
const paths=['apps/native-renderer/src/spatial.rs','apps/native-renderer/src/directional.rs','apps/native-renderer/src/hrtf.rs','apps/native-renderer/src/triangle_support.rs','apps/native-renderer/src/source_extent.rs','apps/native-renderer/src/occlusion.rs','apps/native-renderer/src/lib.rs','apps/native-renderer/src/dsp.rs','apps/native-renderer/src/spatial_cues.rs','apps/native-renderer/src/front_common.rs','apps/native-renderer/src/auxiliary_balance.rs','apps/native-renderer/src/temporal_detail.rs','apps/native-renderer/src/directional_detail.rs','apps/native-renderer/src/object_mixer.rs','crates/sda-native/src/lib.rs','apps/mobile/modules/sda-core/ios/RemoteDiagnostics.swift','apps/native-renderer/src/output_dynamics.rs','apps/native-renderer/src/protocol.rs','apps/native-renderer/src/spatial_layer.rs','apps/mobile/modules/sda-core/ios/SystemAudioBufferPolicy.swift','apps/mobile/modules/sda-core/ios/SystemSpatial360.swift','apps/mobile/modules/sda-core/ios/SdaPlayer.swift','packages/core/src/lib.rs','packages/core/src/ac4_pipeline.rs','packages/core/src/av3a_objects.rs','packages/core/mpegh/bridge.c','scripts/prepare-mpegh.mjs','vendor/macindecode-ac4-decode/src/ajoc/reconstruction.rs','crates/sda-native/src/frame_router.rs','crates/sda-native/src/mpegh.rs'];
paths.push('apps/mobile/App.tsx','apps/mobile/modules/sda-core/ios/SdaModule.swift','apps/mobile/modules/sda-core/ios/SdaBridge.h','apps/mobile/modules/sda-core/ios/DiagnosticSnapshotCache.swift','apps/mobile/modules/sda-core/ios/PlaybackEndDrain.swift','apps/mobile/modules/sda-core/ios/CompressedInput.swift','apps/mobile/modules/sda-core/ios/IndexedCompressedInput.swift','apps/native-renderer/src/apple_spectral.rs','apps/native-renderer/src/metal_bridge.mm','apps/native-renderer/src/metal_bridge.h','apps/native-renderer/src/coreml_bridge.mm','apps/native-renderer/src/coreml_spectral.rs','apps/native-renderer/src/spectral_accelerator.rs','apps/native-renderer/src/spectral_accelerator/coordinator.rs','crates/sda-native/src/ios.rs','crates/sda-native/build.rs');
paths.push('apps/mobile/src/SystemVolumeSlider.tsx','apps/mobile/src/SystemClock.tsx','apps/mobile/src/CircularMiniPlayer.tsx','apps/mobile/src/IOSPlayer.tsx','apps/mobile/src/IOSNativeSettings.tsx','apps/mobile/src/settings-tabs.ts','apps/mobile/src/IOSNativePage.tsx','apps/mobile/src/IOSUIKitTabs.tsx','apps/mobile/src/IOSSystemTabs.tsx','apps/mobile/src/SideNavigationDock.tsx','apps/mobile/src/RemotePlayer.tsx','apps/mobile/modules/sda-core/expo-module.config.json','apps/mobile/modules/sda-core/ios/SdaSystemVolumeModule.swift','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaSystemVolumeModule.kt','apps/mobile/android/app/src/main/java/app/sda/mobile/MainActivity.kt');
paths.push('apps/mobile/src/use-progress-scrubber.ts','apps/mobile/src/SharedMiniPlayerTransition.tsx','apps/mobile/src/mini-player-motion.ts','apps/mobile/src/use-shared-mini-player-transition.ts','apps/mobile/src/PlatformPlayerTabs.tsx','apps/mobile/src/PhoneLandscapeBlur.tsx','apps/mobile/src/phone-landscape-blur-model.ts');
paths.push('crates/sda-native/src/alac_pcm.rs','crates/sda-native/src/stereo_bass_audit.rs','apps/native-renderer/src/stereo_bass.rs','apps/native-renderer/src/bus_renderer.rs','crates/sda-native/src/balance.rs','packages/player/src/player.ts');
paths.push('apps/mobile/app.json','apps/mobile/package.json','apps/mobile/android/app/build.gradle');
paths.push('crates/sda-render-metadata/src/lib.rs','crates/sda-render-metadata/Cargo.toml','packages/core/src/dolby_trim.rs','packages/core/src/eac3_pipeline.rs','packages/core/src/truehd_pipeline.rs','packages/core/Cargo.toml','packages/core/Cargo.lock','apps/native-renderer/src/dolby_trim_render.rs','vendor/truehd/src/structs/oamd.rs','vendor/truehd/Cargo.toml','harletty-bridge/eac3/src/eac3dec/metadata.rs','harletty-bridge/eac3/src/eac3dec/mod.rs','harletty-bridge/eac3/src/lib.rs');
paths.push('crates/sda-native/src/stereo_reference.rs','crates/sda-native/src/av3a_reference.rs','packages/core/src/av3a_pipeline.rs','packages/core/src/loudness.rs','apps/mobile/modules/sda-core/ios/Headers/SdaNative.h');
paths.push('apps/native-renderer/src/reference_convolution.rs','crates/sda-native/src/av3a_reference_renderer.rs','crates/sda-native/src/stereo_reference.rs','apps/mobile/modules/sda-core/ios/PlaybackStorage.swift','apps/mobile/modules/sda-core/ios/Mp4ImportSession.swift','apps/mobile/src/mpeghMp4.ts','packages/demux/src/mp4.ts','vendor/avs3a/src/cnn.rs','vendor/avs3a/src/mc_core.rs','vendor/avs3a/src/mc_backend.rs','vendor/avs3a/src/latent.rs','vendor/avs3a/src/mix_backend.rs','vendor/avs3a/src/neural_qc.rs','vendor/avs3a/src/range_coder.rs');
paths.push('apps/mobile/src/ios-platform-version.ts','apps/mobile/src/IOSMetadataSheet.tsx','apps/mobile/src/IOSMiniPlayerBackdrop.tsx','apps/mobile/src/SideNavigationRail.tsx','crates/sda-native/src/renderer_ack.rs');
const mobileReleaseConfig=JSON.parse(readFileSync(join(root,'apps/mobile/app.json'),'utf8')).expo;
paths.push('apps/mobile/src/PortraitLyricsPager.tsx','apps/mobile/src/mobile-lyrics.ts','apps/mobile/src/embedded-lyrics.ts','apps/mobile/src/lyric-files.ts','apps/mobile/src/use-lyrics-follow.ts','apps/mobile/src/use-lyrics-swipe.ts','apps/mobile/src/use-track-lyrics.ts','apps/mobile/src/player-progress-paint.ts','apps/mobile/src/IOSVerticalTabBar.tsx');
paths.push('apps/mobile/src/KaraokeText.tsx','apps/mobile/src/lyric-karaoke.ts','apps/mobile/src/TabletLandscapePlayer.tsx','apps/mobile/src/tablet-player-layout.ts');
paths.push('apps/head-tracking-helper/src/orientation.rs','crates/sda-native/src/ios.rs','apps/mobile/modules/sda-core/ios/HeadphoneTracking.swift');
paths.push('apps/native-renderer/src/true_peak_guard.rs');
paths.push(...["assets/hrtf/apple-hrtfhq-v1/hrtf/hrtf-set.json","assets/hrtf/apple-hrtfhq-v1/hrtf-dense/hrtf-set.json","apps/native-renderer/src/shared_depth.rs","apps/native-renderer/src/reference_room.rs", "apps/native-renderer/src/live_spatial_cues.rs", "apps/native-renderer/src/convolution.rs", "apps/native-renderer/assets/genelec-reference/manifest.json", "apps/native-renderer/assets/genelec-reference/coefficients.f32", "apps/native-renderer/assets/genelec-reference/8351b-directivity.json.gz", "apps/native-renderer/assets/genelec-reference/NOTICE.md", "scripts/build-genelec-reference.py"]);
paths.push('apps/native-renderer/src/diffuse_field.rs','apps/native-renderer/src/direct_renderer.rs','apps/native-renderer/src/shared_clarity.rs','apps/native-renderer/assets/shared-clarity/recipe.json','apps/native-renderer/examples/prepare_diffuse_field_filter.rs','scripts/prepare-diffuse-field-filters.mjs','scripts/build-shared-hrtfhq.py','scripts/stage-shared-render-experiment.mjs','apps/mobile/modules/sda-core/ios/PersonalHrtfStore.swift','apps/mobile/modules/sda-core/ios/PersonalHrtfTriangleSupport.swift','apps/mobile/modules/sda-core/ios/PersonalHrtfResponseBuilder.swift');
paths.push('apps/native-renderer/src/listening_profile.rs','apps/native-renderer/src/object_mixer.rs','apps/mobile/src/listening-profile.ts','apps/mobile/src/listening-calibration.ts');
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
paths.push('crates/sda-native/src/mp4_extract.rs','vendor/avs3a/src/imdct.rs');
paths.push('packages/core/src/scene_reference.rs');
paths.push('vendor/avs3a/Cargo.toml','vendor/avs3a/Cargo.lock','crates/sda-native/Cargo.lock');
paths.push("apps/mobile/src/mobile-object-activity.ts","apps/mobile/src/cardboard-config.ts","apps/mobile/src/cardboard-renderer.ts","apps/mobile/src/cardboard-pose.ts","apps/mobile/src/cardboard-session.ts","apps/mobile/src/use-cardboard-session.ts","apps/mobile/src/CardboardControls.tsx","apps/mobile/src/ChannelSpeakers.tsx","apps/mobile/src/MobileSceneCamera.tsx","apps/mobile/src/scene-camera-input.ts","apps/mobile/src/BatchedSpaceObjects.tsx","apps/mobile/src/scene-motion.ts","apps/mobile/src/scene-display.ts","apps/mobile/modules/sda-core/ios/SceneDisplayPolicy.swift","apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SceneDisplayPolicy.kt","scripts/patch-ios-scene-frame-rate.cjs","apps/mobile/plugins/with-ios-deployment.js","apps/mobile/src/SpaceVisualPage.tsx","apps/mobile/src/ImmersiveSpaceScene.tsx","apps/mobile/src/space-visual-model.ts","apps/mobile/src/MobileObjectScene.tsx","apps/mobile/src/navigation-preferences.tsx");
paths.push("apps/native-renderer/src/stereo_fifo.rs");
paths.push('apps/mobile/rendering-presets.json','apps/mobile/ios-experiments/active.json');
paths.push('apps/mobile/src/retired-ai-cleanup.ts','apps/mobile/src/scene-frame-guard.ts','apps/mobile/src/SpaceFullscreenButton.tsx','apps/mobile/src/AndroidGlassSettingsButton.tsx','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt');
paths.push('apps/mobile/src/EmbeddedMotionArtwork.tsx','apps/mobile/modules/sda-core/ios/MotionArtworkRange.swift','apps/mobile/modules/sda-core/ios/MotionArtworkSource.swift','apps/mobile/modules/sda-core/ios/MotionArtworkMask.swift','apps/mobile/modules/sda-core/ios/SdaMotionArtworkModule.swift','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/MotionArtworkRange.kt','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaMotionArtworkModule.kt','apps/mobile/modules/sda-core/expo-module.config.json');
// Keep test provenance separate from package creation; no regression runs here.
const hasDispatchStackTest=existsSync(join(root,'crates/sda-native/src/ios_stack_tests.rs'));
paths.push('apps/native-renderer/src/head_motion.rs','apps/native-renderer/src/spatial_presentation.rs');
paths.push('apps/mobile/modules/sda-core/ios/MotionArtworkBackdrop.swift');
paths.push('apps/mobile/src/motion-artwork-header.ts','apps/mobile/src/AndroidSettings.tsx','apps/mobile/src/AndroidChrome.tsx');
paths.push('apps/mobile/src/LyricsDisplayControls.tsx','apps/mobile/src/AndroidSymbol.tsx','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidSymbolModule.kt');
paths.push('apps/native-renderer/src/near_field.rs','apps/native-renderer/src/authored.rs','apps/native-renderer/assets/near-field/ku100-nf-residual-v1.f32','apps/native-renderer/assets/near-field/ku100-nf-residual-v1.json','apps/native-renderer/assets/near-field/NOTICE.md','scripts/build-ku100-near-field.py');
paths.push('apps/native-renderer/src/headphone.rs','apps/native-renderer/src/render_command.rs','apps/native-renderer/src/perceptual_masking.rs');
paths.push('apps/native-renderer/src/bed_export.rs');
if(hasDispatchStackTest)paths.push('crates/sda-native/src/ios_stack_tests.rs');
paths.push('apps/mobile/src/use-drag-slider.ts','apps/mobile/src/PlayerVolumeSlider.tsx');
paths.push('apps/mobile/src/accompanist-lyrics.ts');
paths.push('apps/mobile/src/online-lyrics.ts','apps/mobile/src/qrc-lyrics.ts','apps/mobile/src/current-track-lyrics.tsx','apps/mobile/src/file-open-lyrics.ts','apps/mobile/src/lyric-document-selection.ts');
for (const name of ['qrc-des.js','LICENSE.txt','NOTICE.md','FFLATE-LICENSE.txt']) paths.push('apps/mobile/src/vendor/music-lib/'+name);
paths.push('apps/mobile/src/lyric-identity.ts','scripts/lyric-identity-entry.mjs','scripts/build-lyric-identity.mjs');
for (const name of ['index.js','index.d.ts','opencc.js','wanakana.js','pinyin.js','provenance.json','NOTICE.md','WANAKANA-LICENSE.txt','OPENCC-LICENSE.txt','OPENCC-DATA-LICENSE.txt','PINYIN-LICENSE.txt','THIRD_PARTY_LICENSES.md']) paths.push('apps/mobile/src/vendor/lyric-identity/'+name);
for (const name of ['index.js','provenance.json','LICENSE.txt','NOTICE.md']) paths.push('apps/mobile/src/vendor/accompanist-lyrics-core/'+name);
paths.push('apps/mobile/modules/sda-core/ios/TrackImportQueue.swift');
paths.push('crates/sda-native/src/source_trim.rs','crates/sda-native/src/source_loudness.rs');
paths.push('scripts/patch-ios-tab-accessory.cjs');
paths.push('scripts/patch-ios-tab-accessory-selection.cjs');
paths.push('apps/mobile/src/joc-settings.ts','harletty-bridge/eac3/src/eac3dec/joc.rs','harletty-bridge/eac3/src/eac3dec/pcm.rs','packages/core/src/eac3_pipeline.rs');
paths.push('apps/native-renderer/src/object_extent.rs');
paths.push('apps/native-renderer/src/output_device.rs','apps/mobile/modules/sda-core/ios/OutputDeviceProfile.swift');
paths.push('apps/native-renderer/src/monitor.rs','apps/native-renderer/src/hardware.rs');
paths.push('crates/sda-headphone/Cargo.toml','crates/sda-headphone/Cargo.lock','crates/sda-headphone/src/lib.rs','crates/sda-headphone/src/monitor.rs','crates/sda-headphone/src/main.rs');
paths.push('crates/sda-native/Cargo.toml','crates/sda-native/src/headphone.rs','crates/sda-native/src/headphone/debug.rs');
paths.push('apps/native-renderer/Cargo.toml','apps/native-renderer/Cargo.lock');
paths.push('apps/mobile/modules/sda-core/ios/HeadphoneProfiles.swift','apps/mobile/modules/sda-core/ios/SdaCore.podspec');
paths.push('apps/mobile/src/headphone-profiles.ts','apps/mobile/src/headphone-debug.ts','apps/mobile/src/IOSHeadphoneDebugSettings.tsx');
paths.push('apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/HeadphoneProfiles.kt','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaModule.kt','apps/mobile/modules/sda-core/android/src/main/java/com/sda/nativebridge/SdaEngine.kt');
paths.push('apps/mobile/src/IOSOutputDeviceSettings.tsx');
for(const name of ['NOTICE.md','LICENSE.txt','profile.json','AutoEq-oratory-ParametricEQ.txt','profile-document.json','profile.sdaheadphone']) paths.push('apps/native-renderer/assets/sony-wh1000xm5/'+name);
const sources=Object.fromEntries(paths.map(path=>[path,sha(readFileSync(join(root,path)))]));
const sourceCheckoutCommit=execFileSync('git',['rev-parse','HEAD'],{cwd:root,encoding:'utf8'}).trim();
const sourceCommit=process.env.SDA_SOURCE_COMMIT??process.env.GITHUB_SHA??sourceCheckoutCommit;
if(sourceCommit!==sourceCheckoutCommit)throw Error('iOS runtime source must match the actual checkout');
if(checkInputsOnly){console.log(`Validated ${paths.length} iOS provenance inputs for ${sourceCheckoutCommit}`);process.exit(0);}
const outputPolicy=readFileSync(join(root,'apps/native-renderer/src/output_dynamics.rs'),'utf8');
const outputReference=outputPolicy.match(/target_lufs:\s*(-?\d+(?:\.\d+)?)/);
if(!outputReference)throw Error('Missing final-output reference');
const renderer=readFileSync(join(root,'apps/native-renderer/src/lib.rs'),'utf8');
const stereoBassAlgorithm=renderer.match(/pub const STEREO_BASS_PRESERVATION\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!stereoBassAlgorithm)throw Error('Missing stereo front/bass algorithm');
const spatialBalanceAlgorithm=renderer.match(/pub const SPATIAL_BALANCE_ALGORITHM\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!spatialBalanceAlgorithm)throw Error('Missing spatial balance algorithm');
const balanceSource=readFileSync(join(root,'crates/sda-native/src/balance.rs'),'utf8');
const programmeBalancePolicy=balanceSource.match(/PROGRAMME_BALANCE_POLICY\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!programmeBalancePolicy)throw Error('Missing programme balance policy');
const programmeTarget=balanceSource.match(/PROGRAMME_TARGET_LUFS\s*:\s*f32\s*=\s*(-?\d+(?:\.\d+)?)/);
if(!programmeTarget)throw Error('Missing programme loudness target');
const appleTarget=balanceSource.match(/APPLE_TARGET_LUFS\s*:\s*f32\s*=\s*(-?\d+(?:\.\d+)?)/);
if(!appleTarget)throw Error('Missing Apple loudness target');
const applePolicy=balanceSource.match(/APPLE_LOUDNESS_POLICY\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!applePolicy)throw Error('Missing Apple loudness policy');
const mpeghBalancePolicy=balanceSource.match(/MPEGH_BALANCE_POLICY\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!mpeghBalancePolicy)throw Error('Missing MPEG-H balance policy');
// Match the ordinary-programme branch independently of authored-file overrides.
const outputMakeup=renderer.match(/\blet\s+calibration\s*=\s*if\s+named_format\s*\|\|\s*self\.dolby_spatial_programme_seen\s*\{\s*([\d.]+)\s*\}/);
if(!outputMakeup)throw Error('Missing programme output calibration');
if(/\bcalibration\s*\+\s*if\s+self\.apple_loudness\b/.test(renderer))throw Error('Apple loudness must not add global output makeup');
const finalMix=renderer.slice(renderer.indexOf('fn process_final_output('),renderer.indexOf('fn advance_output_envelopes('));
const sharedFinalOutputProtection=!finalMix.includes('self.spatial_enhancement_enabled');
if(!sharedFinalOutputProtection)throw Error('Spatial switch still controls common output protection');
const core=readFileSync(join(root,'packages/core/src/lib.rs'),'utf8');
const ac4=readFileSync(join(root,'vendor/macindecode-ac4-decode/src/ajoc/reconstruction.rs'),'utf8');
const value=(text,name)=>{const match=text.match(new RegExp(name+'\\s*:\\s*usize\\s*=\\s*(\\d+)'));if(!match)throw Error('Missing build metadata constant: '+name);return Number(match[1]);};
const library=resolve(process.env.CARGO_TARGET_DIR??join(root,'crates/sda-native/target'),'aarch64-apple-ios/release/libsda_native.a');
const libraryHash=createHash('sha256');for await(const chunk of createReadStream(library))libraryHash.update(chunk);
const upmixTrimMatch=readFileSync(join(root,'crates/sda-native/src/alac_pcm.rs'),'utf8').match(/SDA_UPMIX_LEVEL_TRIM_DB\s*:\s*f32\s*=\s*(-?\d+(?:\.\d+)?)/);
if(!upmixTrimMatch)throw Error('Missing native SDA upmix level calibration');
const mobileRequire=createRequire(join(root,'apps/mobile/package.json'));
const {files:tabAccessoryFiles,markers:tabAccessoryPatchMarkers}=createRequire(import.meta.url)('./patch-ios-tab-accessory.cjs');
const tabAccessoryNativeSources={};
const screensRoot=resolve(mobileRequire.resolve('react-native-screens/package.json'),'..');
for(const[kind,relative]of Object.entries(tabAccessoryFiles)){
 const bytes=readFileSync(join(screensRoot,relative));const text=bytes.toString('utf8');
 if(!text.includes(tabAccessoryPatchMarkers[kind]))throw Error('Missing native tab accessory patch: '+kind);
 if(kind==='descriptor'&&text.includes('tabsBottomAccessoryShadowNode.setSize(stateData.frameSize)'))throw Error('Unchanged accessory size still dirties Yoga');
 if(kind==='state'&&(!text.includes('UpdateMode::Asynchronous')||text.includes('unstable_Immediate')))throw Error('Accessory geometry must not synchronously block UIKit');
 if(kind==='host'&&!text.includes('_sdaReusableBottomAccessory'))throw Error('Missing stable native tab accessory identity');
 tabAccessoryNativeSources[relative]=sha(bytes);
}

const tabSelectionPatch=createRequire(import.meta.url)('./patch-ios-tab-accessory-selection.cjs');
for(const relative of Object.values(tabSelectionPatch.files)){
 const bytes=readFileSync(join(screensRoot,relative));
 if(!bytes.includes(Buffer.from(tabSelectionPatch.POLICY)))throw Error('Missing native pre-selection accessory preparation: '+relative);
 tabAccessoryNativeSources[relative]=sha(bytes);
}
const sceneDisplayLinkSources={};
for(const [module,relative] of [['expo-gl','ios/GLView.swift'],['react-native','React/Base/RCTDisplayLink.m']]){
 const data=readFileSync(join(resolve(mobileRequire.resolve(module+'/package.json'),'..'),relative));
 if(!data.includes(Buffer.from('SDA_SCENE_FRAME_RATE')))throw Error('Native scene frame-rate patch missing: '+module);
 sceneDisplayLinkSources[module]=sha(data);
}
if(mobileReleaseConfig.ios.infoPlist.CADisableMinimumFrameDurationOnPhone!==true)throw Error('ProMotion Info.plist configuration missing');
const referenceMonitorAlgorithm=readFileSync(join(root,'apps/native-renderer/src/reference_room.rs'),'utf8').match(/ALGORITHM:\s*&str\s*=\s*"([^"]+)"/)?.[1];
if(!referenceMonitorAlgorithm)throw Error('Missing reference room identity');
const nativeDispatchStackRegression={passed:false,executed:false,callerStackBytes:512*1024,host:'Apple native host',test:'ios_factory_fits_dispatch_stack_across_repeated_track_opens',sourceCommit};
const motionPreferences=readFileSync(join(root,'apps/mobile/src/navigation-preferences.tsx'),'utf8');
const lyricRomanizationDefault=/const defaults[^\n]*lyricsShowRomanization:\s*(true|false)/.exec(motionPreferences);
const lyricTranslationDefault=/const defaults[^\n]*lyricsShowTranslation:\s*(true|false)/.exec(motionPreferences);
if(!lyricRomanizationDefault||!lyricTranslationDefault)throw Error('Missing lyric display preference defaults');
const motionDefault=motionPreferences.match(/const defaults[^\n]*motionArtwork:\s*(true|false)/);
if(!motionDefault)throw Error('Missing motion artwork default');
const motionRange=readFileSync(join(root,'apps/mobile/modules/sda-core/ios/MotionArtworkRange.swift'),'utf8');
const motionSchemaBytes='97,109,100,108,45,109,111,116,105,111,110,47,49';
if(!motionRange.includes(motionSchemaBytes)||!motionRange.includes('== \"tall\"'))throw Error('Missing portrait embedded video reader');
const presentationSource=readFileSync(join(root,'apps/native-renderer/src/spatial_presentation.rs'),'utf8');
const spatialPresentationAlgorithm=/pub const ALGORITHM:\s*&str\s*=\s*"([^"]+)"/.exec(presentationSource)?.[1];
if(spatialPresentationAlgorithm!=='microturn-precedence-envelopment-v1')throw Error('Missing native spatial presentation revision');
const info={lyricOnlineSchedulingPolicy:"parallel-verified-providers-and-proof-v1",lyricOnlineStartupPolicy:"file-open-parallel-content-hash-v1",lyricMetadataTagsPolicy:"explicit-lyrics-tags-v1",lyricIdentityPolicy:"original-and-authored-romaji-local-proof-v1",lyricOnlineLookupPolicy:"bounded-content-verified-cross-language-v3",onlineLyricsDefaultEnabled:true,onlineLyricsPersistentCache:false,lyricParserPolicy:"accompanist-core-0.5.1-and-sda-ttml-v1",playerSliderInteractionPolicy:"relative-drag-only-v1",embeddedMotionArtwork:{schema:'amdl-motion/1',variant:'tall',defaultEnabled:motionDefault[1]==='true',sourceRanges:true,listUsesStaticPoster:true},motionArtworkBackdropColorPolicy:"source-color-blur-v1",motionArtworkPlaybackPolicy:"native-forward-loop-v1",motionArtworkFeatherPolicy:"owned-render-layer-v1",motionArtworkHeaderPolicy:"portrait-track-head-v2",motionArtworkHideHeaderDefault:false,lyricWhitespacePolicy:"untimed-span-spaces-v1",lyricDisplayControlsPolicy:"independent-annotations-v1",lyricControlsAppearancePolicy:"native-settings-glass-v1",lyricRomanizationIcon:"text.bubble",lyricControlsIconSize:16,lyricControlsButtonSize:44,lyricRomanizationDefaultEnabled:lyricRomanizationDefault[1]==='true',lyricTranslationDefaultEnabled:lyricTranslationDefault[1]==='true',sdaSpatialIntegratedReference:true,spatialPresentationAlgorithm,spatialPresentationRequiresBalance:true,spatialPresentationPersistentAudioCache:false,referenceMonitorAlgorithm,referenceMonitorUsesSongCache:false,fullscreenStatusBarPolicy:'native-screen-controller-v1',sceneDisplayLinkSources,sceneDefaultFps:60,sceneOptionalFps:120,sourceCommit,sourceCheckoutCommit,packagingWorkflowCommit:process.env.GITHUB_WORKFLOW_SHA??process.env.GITHUB_SHA??sourceCommit,provenanceRecorderSha256:sha(readFileSync(fileURLToPath(import.meta.url))),appVersion:mobileReleaseConfig.version,appBuildNumber:mobileReleaseConfig.ios.buildNumber,packagingMode:'device-package-only',dolbyDownmixTrims:true,downmixTrimLayoutPolicy:'surround-height-tier-v1',decoderSubmoduleCommit:execFileSync('git',['-C','harletty-bridge','rev-parse','HEAD'],{cwd:root,encoding:'utf8'}).trim(),systemMediaVolume:true,systemVolumeOnlyWritesOnInteraction:true,systemVolumeKeepsUnityDspGain:true,landscapeSystemClock:true,circularMiniPlayer:true,sharedMiniPlayerTransition:"independent-straight-paths-v1",sharedMiniPlayerArtworkBelowEdge:true,sharedMiniPlayerGraphPolicy:'idle-prepared-and-retained-v1',collapsedHomeMiniPlayerSpace:true,androidPhoneLandscape:true,appleComputePolicy:'foreground-metal-background-coreml-cpu-and-neural-engine-v1',requiresFp32AndRealtimeQualification:true,atomicIOSPlaybackSnapshot:true,diagnosticsNeverWaitForPlayer:true,tabAccessoryLayoutPolicy:'native-size-guard-with-async-geometry-and-stable-identity-v2',tabAccessoryNativeSources,tabAccessorySelectionPolicy:'native-prepare-before-user-selection-v1',iosContainerCodecRouting:true,iosSourceCodecBoundAtCreation:true,iosSourceCodecValidatedOnFeed:true,trackSwitchClearsCodec:true,truehdDetection:'validated-major-sync-frame',emptyDecodedOutputIsError:true,programmeOutputMakeupDb:Number(outputMakeup[1]),appleLoudnessOffsetDb:0,appleLoudnessTargetLufs:Number(appleTarget[1]),appleLoudnessPolicy:applePolicy[1],appleLoudnessAttenuationOnly:true,appleLoudnessMetadataFixedBeforePCM:true,appleLoudnessDefaultEnabled:false,appleLoudnessRequiresVolumeBalance:true,stereoProgrammeMakeupDb:0,stereoProgrammeBalancePolicy:'fixed-source-trim-and-live-balance-v1',stereoSourceGainDb:-12,av3aSourceGainDb:-12,stereoReferencePreparedAtImport:false,av3aReferencePreparedAtImport:false,stereoWaitsForLoudness:false,av3aWaitsForLoudness:false,stereoLoudnessUsesPersistentCache:false,sourceReferenceTargetLufs:Number(programmeTarget[1]),mpeghSourceNormalizationPolicy:'fixed-360ra-source-trim-v1',mpeghSourceGainDb:-12,mpeghReferencePreparedAtImport:false,mpeghScalarReferencesPersisted:false,mpeghWaitsForLoudness:false,mpeghNativeBalanceStartupSeconds:0,mpeghNativeBalancePolicy:mpeghBalancePolicy[1],mpeghSourceTagReferenceLufs:Number(programmeTarget[1]),mpeghSourceTagAppleTargetLufs:Number(appleTarget[1]),mpeghNativeBalanceUsesSourceScene:false,mpeghNativeBalanceUsesLoudnessMeter:false,mpeghNativeBalanceFixedBeforePCM:true,finalOutputLufsHardLimit:false,finalLufsControllerActive:false,stereoCodecAnnouncement:"common-pcm-queue-v1",stereoBassPreservation:stereoBassAlgorithm[1],programmeBalancePolicy:programmeBalancePolicy[1],nativeSdaUpmixTrimDb:Number(upmixTrimMatch[1]),target:'aarch64-apple-ios',outputReferenceLufs:Number(outputReference[1]),sharedFinalOutputProtection,liveLoudnessDucking:false,spatialBalanceAlgorithm:spatialBalanceAlgorithm[1],testsExecuted:false,nativeDispatchStackRegression,devicePlaybackTested:false,simulatorBuilt:false,maxDecodedSources:value(core,'MAX_DECODED_SOURCE_CHANNELS'),ac4ReconstructedSources:value(ac4,'MAX_RECONSTRUCTED_OBJECTS'),nativeLibrarySha256:libraryHash.digest('hex'),sources};
info.jocSparsePredictorComparison={defaultEnabled:false,enabledPolicy:'restart-on-input-switch',disabledPolicy:'existing-running-scalar',nativeCommand:'jocSparsePredictorRestart',scope:'48kHz-5-input-downmix-3',preservesQmfHistory:true};
const extentSource=readFileSync(join(root,'apps/native-renderer/src/object_extent.rs'),'utf8');
const objectExtentAlgorithm=extentSource.match(/ALGORITHM:\s*&str\s*=\s*"([^"]+)"/)?.[1];
if(!objectExtentAlgorithm)throw Error('Missing native object extent identity');
info.objectExtent={algorithm:objectExtentAlgorithm,scope:'shared-measured-48kHz-enhanced-nondiffuse-3d-objects',
    filterTaps:value(extentSource,'TAPS'),preparationFftSize:value(extentSource,'FFT'),extraDelaySamples:0,runtimeConvolversPerObject:1,coefficientLossFallback:0.01,
    programmeAnalysis:false,persistentAudioCache:false,deviceListeningVerified:false};
const outputDeviceProfile=JSON.parse(readFileSync(join(root,'apps/native-renderer/assets/sony-wh1000xm5/profile.json'),'utf8'));
info.outputDeviceCompensation={algorithm:outputDeviceProfile.algorithm,sourceRevision:outputDeviceProfile.sourceRevision,
    sonyWh1000xm5:{preampDb:outputDeviceProfile.preampDb,strength:outputDeviceProfile.sourceStrength,bands:outputDeviceProfile.bands},
    selection:'native-single-output-explicit-uid-binding',unknownDevice:'reference',coldSelectionBeforePCM:true,
    deviceDiscoveryAtFileOpen:false,deviceNameUsedForMatching:false,deviceSelectionEvents:'module-route-capability-foreground-settings',
    xm5SystemPathFallback:'native-binaural-on-file-open',programmeAnalysis:false,persistentAudioCache:false,
    deviceListeningVerified:false};
info.headphoneProfiles={format:'sdaheadphone/1.3',monitorParameters:['level','outputs','bass','hardware'],perEarHptf:['bands','gainDb','delaySamples','inverted','firCoefficients'],nativeMonitorExecution:true,magic:'SDAHPF\r\n',sharedNativeCodec:true,sampleRate:48000,
    maxFileBytes:262144,maxBands:32,mobileParametersReadOnly:true,importBeforeBinding:true,deviceIdentityInProfile:false,
    selection:'native-prepared-profile-per-local-output-uid',deviceDiscoveryAtSongOpen:false,programmeAnalysis:false,persistentAudioCache:false,
    desktopEditor:'native-authoring-tool',debug:{transport:'paired-tls-direct-ip',phoneApprovalRequired:true,previewInMemory:true,
        requiresNativeBackend:true,stages:'accepted-prepared-active-sequences',restoreOnDisconnect:true,restoreOnRouteChange:true,stopOnBackground:true},
    deviceListeningVerified:false};
writeFileSync(join(output,'build-info.json'),JSON.stringify(info,null,2)+'\n');
console.log('Recorded device package source revision and library provenance.');
