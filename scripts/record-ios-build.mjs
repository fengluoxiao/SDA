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
const paths=['apps/native-renderer/src/spatial.rs','apps/native-renderer/src/directional.rs','apps/native-renderer/src/hrtf.rs','apps/native-renderer/src/source_extent.rs','apps/native-renderer/src/occlusion.rs','apps/native-renderer/src/lib.rs','apps/native-renderer/src/dsp.rs','apps/native-renderer/src/spatial_cues.rs','apps/native-renderer/src/front_common.rs','apps/native-renderer/src/auxiliary_balance.rs','apps/native-renderer/src/temporal_detail.rs','apps/native-renderer/src/directional_detail.rs','apps/native-renderer/src/object_mixer.rs','crates/sda-native/src/lib.rs','apps/mobile/modules/sda-core/ios/RemoteDiagnostics.swift','apps/native-renderer/src/output_dynamics.rs','apps/native-renderer/src/protocol.rs','apps/native-renderer/src/spatial_layer.rs','apps/mobile/modules/sda-core/ios/SystemAudioBufferPolicy.swift','apps/mobile/modules/sda-core/ios/SystemSpatial360.swift','apps/mobile/modules/sda-core/ios/SdaPlayer.swift','packages/core/src/lib.rs','packages/core/src/ac4_pipeline.rs','packages/core/src/av3a_objects.rs','packages/core/mpegh/bridge.c','scripts/prepare-mpegh.mjs','vendor/macindecode-ac4-decode/src/ajoc/reconstruction.rs','crates/sda-native/src/frame_router.rs','crates/sda-native/src/mpegh.rs'];
paths.push('apps/mobile/App.tsx','apps/mobile/modules/sda-core/ios/SdaModule.swift','apps/mobile/modules/sda-core/ios/SdaBridge.h','apps/mobile/modules/sda-core/ios/DiagnosticSnapshotCache.swift','apps/mobile/modules/sda-core/ios/PlaybackEndDrain.swift','apps/mobile/modules/sda-core/ios/CompressedInput.swift','apps/mobile/modules/sda-core/ios/IndexedCompressedInput.swift','apps/native-renderer/src/apple_spectral.rs','apps/native-renderer/src/metal_bridge.mm','apps/native-renderer/src/metal_bridge.h','apps/native-renderer/src/coreml_bridge.mm','apps/native-renderer/src/coreml_spectral.rs','apps/native-renderer/src/spectral_accelerator.rs','apps/native-renderer/src/spectral_accelerator/coordinator.rs','crates/sda-native/src/ios.rs','crates/sda-native/build.rs');
paths.push('apps/mobile/src/SystemVolumeSlider.tsx','apps/mobile/src/SystemClock.tsx','apps/mobile/src/CircularMiniPlayer.tsx','apps/mobile/src/IOSPlayer.tsx','apps/mobile/src/IOSNativeSettings.tsx','apps/mobile/src/IOSNativePage.tsx','apps/mobile/src/IOSUIKitTabs.tsx','apps/mobile/src/IOSSystemTabs.tsx','apps/mobile/src/SideNavigationDock.tsx','apps/mobile/src/RemotePlayer.tsx','apps/mobile/modules/sda-core/expo-module.config.json','apps/mobile/modules/sda-core/ios/SdaSystemVolumeModule.swift','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaSystemVolumeModule.kt','apps/mobile/android/app/src/main/java/app/sda/mobile/MainActivity.kt');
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
const sha=bytes=>createHash('sha256').update(bytes).digest('hex');
paths.push('crates/sda-native/src/mp4_extract.rs','vendor/avs3a/src/imdct.rs');
paths.push('packages/core/src/scene_reference.rs');
paths.push('vendor/avs3a/Cargo.toml','vendor/avs3a/Cargo.lock','crates/sda-native/Cargo.lock');
paths.push("apps/mobile/src/mobile-object-activity.ts","apps/mobile/src/cardboard-config.ts","apps/mobile/src/cardboard-renderer.ts","apps/mobile/src/cardboard-pose.ts","apps/mobile/src/cardboard-session.ts","apps/mobile/src/use-cardboard-session.ts","apps/mobile/src/CardboardControls.tsx","apps/mobile/src/ChannelSpeakers.tsx","apps/mobile/src/MobileSceneCamera.tsx","apps/mobile/src/scene-camera-input.ts","apps/mobile/src/BatchedSpaceObjects.tsx","apps/mobile/src/scene-motion.ts","apps/mobile/src/scene-display.ts","apps/mobile/modules/sda-core/ios/SceneDisplayPolicy.swift","apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SceneDisplayPolicy.kt","scripts/patch-ios-scene-frame-rate.cjs","apps/mobile/plugins/with-ios-deployment.js","apps/mobile/src/SpaceVisualPage.tsx","apps/mobile/src/ImmersiveSpaceScene.tsx","apps/mobile/src/space-visual-model.ts","apps/mobile/src/MobileObjectScene.tsx","apps/mobile/src/navigation-preferences.tsx");
paths.push("apps/native-renderer/src/stereo_fifo.rs");
paths.push('apps/mobile/rendering-presets.json','apps/mobile/ios-experiments/active.json');
paths.push('apps/mobile/src/retired-ai-cleanup.ts','apps/mobile/src/scene-frame-guard.ts','apps/mobile/src/SpaceFullscreenButton.tsx','apps/mobile/src/AndroidGlassSettingsButton.tsx','apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt');
// Keep test provenance separate from package creation; no regression runs here.
if(existsSync(join(root,'crates/sda-native/src/ios_stack_tests.rs')))paths.push('crates/sda-native/src/ios_stack_tests.rs');
paths.push('apps/native-renderer/src/near_field.rs','apps/native-renderer/src/authored.rs');
paths.push('apps/mobile/modules/sda-core/ios/TrackImportQueue.swift');
paths.push('crates/sda-native/src/source_trim.rs','apps/native-renderer/src/realtime_balance.rs');
paths.push('scripts/patch-ios-tab-accessory.cjs');
paths.push('scripts/patch-ios-tab-accessory-selection.cjs');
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
const programmeBalancePolicy=readFileSync(join(root,'crates/sda-native/src/balance.rs'),'utf8').match(/PROGRAMME_BALANCE_POLICY\s*:\s*&str\s*=\s*"([^"]+)"/);
if(!programmeBalancePolicy)throw Error('Missing programme balance policy');
// Match the ordinary-programme branch independently of authored-file overrides.
const outputMakeup=renderer.match(/\blet\s+calibration\s*=\s*if\s+named_format\s*\|\|\s*self\.dolby_spatial_programme_seen\s*\{\s*([\d.]+)\s*\}/);
if(!outputMakeup)throw Error('Missing programme output calibration');
const appleLoudnessOffset=renderer.match(/\bcalibration\s*\+\s*if\s+self\.apple_loudness\s*\{\s*([\d.]+)\s*\}/);
if(!appleLoudnessOffset)throw Error('Missing optional Apple loudness offset');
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
const info={sdaSpatialIntegratedReference:true,referenceMonitorAlgorithm,referenceMonitorUsesSongCache:false,fullscreenStatusBarPolicy:'native-screen-controller-v1',sceneDisplayLinkSources,sceneDefaultFps:60,sceneOptionalFps:120,sourceCommit,sourceCheckoutCommit,packagingWorkflowCommit:process.env.GITHUB_WORKFLOW_SHA??process.env.GITHUB_SHA??sourceCommit,provenanceRecorderSha256:sha(readFileSync(fileURLToPath(import.meta.url))),appVersion:mobileReleaseConfig.version,appBuildNumber:mobileReleaseConfig.ios.buildNumber,packagingMode:'device-package-only',dolbyDownmixTrims:true,downmixTrimLayoutPolicy:'surround-height-tier-v1',decoderSubmoduleCommit:execFileSync('git',['-C','harletty-bridge','rev-parse','HEAD'],{cwd:root,encoding:'utf8'}).trim(),systemMediaVolume:true,systemVolumeOnlyWritesOnInteraction:true,systemVolumeKeepsUnityDspGain:true,landscapeSystemClock:true,circularMiniPlayer:true,sharedMiniPlayerTransition:"independent-straight-paths-v1",sharedMiniPlayerArtworkBelowEdge:true,sharedMiniPlayerGraphPolicy:'idle-prepared-and-retained-v1',collapsedHomeMiniPlayerSpace:true,androidPhoneLandscape:true,appleComputePolicy:'foreground-metal-background-coreml-cpu-and-neural-engine-v1',requiresFp32AndRealtimeQualification:true,atomicIOSPlaybackSnapshot:true,diagnosticsNeverWaitForPlayer:true,tabAccessoryLayoutPolicy:'native-size-guard-with-async-geometry-and-stable-identity-v2',tabAccessoryNativeSources,tabAccessorySelectionPolicy:'native-prepare-before-user-selection-v1',iosContainerCodecRouting:true,iosSourceCodecBoundAtCreation:true,iosSourceCodecValidatedOnFeed:true,trackSwitchClearsCodec:true,truehdDetection:'validated-major-sync-frame',emptyDecodedOutputIsError:true,programmeOutputMakeupDb:Number(outputMakeup[1]),appleLoudnessOffsetDb:Number(appleLoudnessOffset[1]),appleLoudnessDefaultEnabled:false,appleLoudnessRequiresVolumeBalance:true,stereoProgrammeMakeupDb:0,stereoProgrammeBalancePolicy:'fixed-source-trim-and-live-balance-v1',stereoSourceGainDb:-12,av3aSourceGainDb:-12,stereoReferencePreparedAtImport:false,av3aReferencePreparedAtImport:false,stereoWaitsForLoudness:false,av3aWaitsForLoudness:false,stereoLoudnessUsesPersistentCache:false,sourceReferenceTargetLufs:-18,mpeghSourceNormalizationPolicy:'fixed-360ra-source-trim-v1',mpeghSourceGainDb:-12,mpeghReferencePreparedAtImport:false,mpeghScalarReferencesPersisted:false,mpeghWaitsForLoudness:false,mpeghNativeBalanceStartupSeconds:0,mpeghNativeBalancePolicy:'native-current-quantum-360ra-v1',mpeghNativeBalanceUsesSourceScene:false,mpeghNativeBalanceUsesLoudnessMeter:false,mpeghNativeBalanceFixedBeforePCM:false,mpeghNativeBalanceCurrentQuantum:true,mpeghNativeBalancePrePlaybackAnalysis:false,mpeghNativeBalanceDetector:'current-render-quantum-k-weighted-energy',mpeghNativeBalanceAdditionalLatencyFrames:0,mpeghNativeBalanceRetainsPCM:false,finalOutputLufsHardLimit:false,finalLufsControllerActive:false,stereoCodecAnnouncement:"common-pcm-queue-v1",stereoBassPreservation:stereoBassAlgorithm[1],programmeBalancePolicy:programmeBalancePolicy[1],nativeSdaUpmixTrimDb:Number(upmixTrimMatch[1]),target:'aarch64-apple-ios',outputReferenceLufs:Number(outputReference[1]),sharedFinalOutputProtection,liveLoudnessDucking:true,liveLoudnessDuckingScope:'mpegh-volume-balance-only',spatialBalanceAlgorithm:spatialBalanceAlgorithm[1],testsExecuted:false,nativeDispatchStackRegression,devicePlaybackTested:false,simulatorBuilt:false,maxDecodedSources:value(core,'MAX_DECODED_SOURCE_CHANNELS'),ac4ReconstructedSources:value(ac4,'MAX_RECONSTRUCTED_OBJECTS'),nativeLibrarySha256:libraryHash.digest('hex'),sources};
writeFileSync(join(output,'build-info.json'),JSON.stringify(info,null,2)+'\n');
console.log('Recorded device package source revision and library provenance.');
