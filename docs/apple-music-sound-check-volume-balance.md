# Apple Music Android Sound Check / volume normalization reverse-engineering report

## Artifacts and provenance

Primary current package:

- Package: `com.apple.android.music`
- Version: `7.1.0`, versionCode `1635`, minSdk `30`, targetSdk `36`
- Download entry: `https://d.apkpure.com/b/APK/com.apple.android.music?version=latest`
- Mirror: APKPure (`Apple+Music_7.1.0_APKPure.xapk`)
- XAPK SHA-256: `0e29e352518dc4e01e62fc4290787682d5811091f206c14f3dcf4566fcef6620`
- Base APK SHA-256: `1e0696a8bb590f4281e9302fcb5831b9383323da9227f102a6459b77c871ce9b`
- ARM64 split SHA-256: `0609ab1313f48a89dac8c31671e996ba22f21f407bef1251355aa567f2a225b3`
- APK signature scheme: v2 and v3 valid according to Androguard.
- Apple signer certificate SHA-256: `88ba590ec2e1ea33c4458daf59489faee2cef297a9b4071e18cf82ef531100aa` (identical to the Apple signer in the older 5.2.1 package checked).

Comparison package:

- Version `5.2.1`, versionCode `1545`, downloaded through `apkeep` from APKPure.
- XAPK SHA-256: `4f95140d2782f566308f704cfc68c3d2d43ea97c3f87163fe5ff8a73b427c4c8`
- Base APK SHA-256: `b2f69aacccc701168ccfceebdde6e9ad2e209cdba7bc426c6298b09678068fee`

The mirror is not the official Play Store endpoint, so provenance is separated from behavior: both artifacts carry the same Apple signing certificate, the 7.1.0 artifact passes v2/v3 verification, and the code below is from the signed package itself. The download was used only for static research; no DRM or account bypass was attempted.

## Confirmed behavior in Apple Music Android 7.1.0

### 1. Normal Music Android targets -14 LUFS; only a Rivian client targets -16 LUFS

Both audio renderer implementations compute the target identically:

- `jadx-out-7.1.0/sources/com/apple/android/music/playback/renderer/SVAudioRendererV2.java:133-135`
- `jadx-out-7.1.0/sources/com/apple/android/music/playback/renderer/SVMediaCodecAudioRenderer.java:39-41`

```java
TARGET_LOUDNESS_LUFS = v57.a().n() ? -16 : -14;
```

`v57.a().n()` delegates to `t57.n()`:

- `jadx-out-7.1.0/sources/defpackage/t57.java:73-84,170-177`
- `t57.c()` concatenates `Build.MANUFACTURER` and `Build.MODEL` (unless the model already starts with the manufacturer), strips all non-alphanumeric characters, lowercases the result, and checks whether it contains `"rivian"`.
- `m46.c()` is the source of the raw client identifier: `jadx-out-7.1.0/sources/defpackage/m46.java:27-32`.

Conclusion: a normal Music Android client has a `-14 LUFS` target. Only a client identifier containing `rivian` uses `-16 LUFS`.

This is a 7.1.0 behavior change from 5.2.1, whose renderer hardcoded `-16`.

### 2. Loudness is read from track metadata before playback; the client does not analyze the PCM stream

For MP4/QuickTime audio, `Mp4Extractor` first reads track-level loudness from the track `udta` `ludt` atom (`tlou`) and, if absent, falls back to the movie-level `iTunNORM` comment:

- `jadx-out-7.1.0/sources/com/google/android/exoplayer2/extractor/mp4/AtomParsers.java:848-925,2670-2697`
- `jadx-out-7.1.0/sources/com/google/android/exoplayer2/extractor/mp4/Mp4Extractor.java:276-335`
- `jadx-out-7.1.0/sources/com/google/android/exoplayer2/extractor/LoudnessInfoHolder.java:18-83`

`AtomParsers` stores the parsed value with `Format.copyWithLoudness(...)`. `Mp4Extractor` fills `Format.loudness` from `iTunNORM` only when the container did not already provide `tlou`. The only assignments to `Format.loudness` found in the ExoPlayer and playback source trees are those metadata paths.

`iTunNORM` handling in 7.1.0:

1. Reads the two average-perceived-power coefficients and the two peak-amplitude coefficients.
2. Uses `fMax = max(power[0], power[1])` and `fMax2 = max(peak[0], peak[1])`.
3. Computes `fSqrt = sqrt(1000 / fMax)`.
4. Caps the gain at the peak ceiling: if `fSqrt * fMax2 >= 29200`, sets `fSqrt = 29200 / fMax2`.
5. Converts this to a source loudness value with `REFERENCE_LOUDNESS_LUFS = -16`:

```text
loudness = round((-16 - 20*log10(fSqrt)) * 10) / 10
```

This is in `LoudnessInfoHolder.java:22-49`. Positive-value guards prevent division by zero.

The older 5.2.1 package stored `round(20*log10(fSqrt), 1)` and then targeted `-16`; 7.1.0 corrected the iTunNORM reference conversion and moved normal playback to `-14`.

### 3. Sound Check is one fixed per-track gain, applied before playback

The renderer computes:

```text
gain = 10^((targetLufs - sourceLoudnessLufs) / 20)
```

and clamps the result to `[0, 1]`:

- `jadx-out-7.1.0/sources/com/apple/android/music/playback/util/AudioRendererUtil.java:15-29`

Therefore:

- A track louder than the target is attenuated to the target.
- A quieter track is never boosted (`gain > 1` becomes `1`).
- If `Format.loudness` is `NaN`/missing, gain is `1`.
- The gain is computed once when the format is configured and multiplied into the normal player volume in `AudioSink.setVolume(...)`.
- There is no per-block BS.1770/LUFS analyzer and no volume rider in this path.

Relevant call sites:

- `SVAudioRendererV2.java:691-731,802-806,940-958`
- `SVMediaCodecAudioRenderer.java:67-99,109-125`

### 4. Format gate: AAC/ALAC are normalized; Dolby codecs bypass Sound Check on Android

This is the most important limitation for comparing with SDA's Dolby/360RA formats.

- `SVAudioRendererV2.supportsFormat()` accepts only `audio/aac` and `audio/alac` (`SVAudioRendererV2.java:1306-1315`). Its Sound Check path applies to those formats.
- `SVMediaCodecAudioRenderer` handles the other platform codecs. It explicitly checks `isAacFormat()` before applying Sound Check (`SVMediaCodecAudioRenderer.java:58-65,75-83,117-124`).
- Apple Music's HLS/track-selection code identifies Dolby Audio as AC-3/E-AC-3 and Dolby Atmos as E-AC-3-JOC:
  - `playback/player/AudioCodec.java:14-15`
  - `playback/player/HlsFormat.java:96-98`
  - `playback/player/ExoMediaPlayer.java:626-639`
  - `playback/player/mediasource/AppleHlsPlaylistParser.java:375-378`
  - `playback/player/PlayerTrackSelector.java:314-356`

Because `SVAudioRendererV2` rejects E-AC-3/AC-3 and `SVMediaCodecAudioRenderer` normalizes only AAC, Apple Music Android 7.1.0 **does not apply Sound Check to its Dolby Atmos / Dolby Audio streams**. It falls back to `soundCheckGain = 1.0` for those codecs.

This means Apple Music Android is evidence for metadata-driven fixed gain on AAC/ALAC, but it is not evidence that Apple normalizes Dolby/spatial streams across formats on Android. That matches the user's observation that comparing 360RA with Dolby exposes a gap that a simple copy of Android Apple Music's Sound Check would not close.

### 5. The server `loudnessCurve` is for transitions, not normal Sound Check

Apple's Media API models include server audio-analysis attributes named `loudness`, `loudnessCurve`, `fades`, etc. In the playback code, `loudnessCurve` is passed into the native transition feature only from `PlayerAudioFadeControl`:

- `jadx-out-7.1.0/sources/com/apple/android/music/playback/player/PlayerAudioFadeControl.java:423-445,619-639`

That is crossfade/transition automation. It is separate from `Format.loudness` and from the fixed Sound Check multiplier applied during ordinary playback.

## Native-library check

The 7.1.0 ARM64 native libraries were scanned by printable strings and ELF dynamic/static symbol tables. Relevant findings:

- `libandroidappmusic.so` exposes `FeatureParams_setLoudnessCurve` and `FeatureParams_loudnessCurve` for the transition feature.
- `libmedialibrarycore.so` exposes database fields/methods for `relative_volume` and `volume_normalization_energy`.
- No BS.1770/LUFS analyzer, ReplayGain parser, true-peak limiter, or general Sound Check DSP symbol was found in the native libraries.
- The `SBR...Limiter*` symbols in `libandroidappmusic.so` belong to HE-AAC SBR decoding, not programme loudness limiting.

This supports the Java-path finding: normal Sound Check is metadata-derived fixed gain in the renderer. Stripped native code can hide implementation details, but the explicit Java renderer path is complete and does not call a native loudness analyzer.

## Practical conclusion for SDA

Apple Music Android's ordinary Sound Check satisfies the constraints the user set:

- starts immediately;
- does not analyze the first second or the whole file on open;
- does not require a PCM/loudness cache;
- does not change gain after several seconds;
- uses one fixed gain before playback;
- never boosts quiet material.

The tradeoff is also explicit: if a file has no `tlou`/`iTunNORM` metadata, Apple uses unity gain. And on Android, Apple bypasses Sound Check entirely for Dolby Atmos/Dolby Audio codecs. Therefore copying Apple's client logic can fix a metadata/reference bug and eliminate moving gain, but it cannot by itself create a valid fixed loudness reference for SDA's 360RA/E-AC-3-JOC/spatial files that lack usable metadata. For those, SDA needs a deterministic per-format source calibration or a metadata source that exists before playback; live PCM analysis or dynamic ducking would violate the user's requirements.

## SDA implementation and limits

SDA keeps its ordinary volume-balance target at `-18 LUFS`. When “对齐 Apple 响度” is enabled, the native path uses the normal Apple Music Android 7.1.0 target of `-14 LUFS`. A valid source tag selects one attenuation-only gain before the first PCM. The setting no longer adds the old global `+1.5 dB` renderer makeup, and it bypasses the legacy fixed source trim so the tagged gain is not followed by another `-12 dB` cut. For example, an ALAC source tagged at `-11 LUFS` now receives `-3 dB` in Apple mode, not `-15 dB`. A missing tag means unity in Apple mode; it does not trigger a scan or a stored measurement.

The metadata reader precedence is:

1. MP4 track `udta/ludt/tlou` loudness;
2. `iTunNORM`, converted with the 7.1.0 formula above;
3. an explicit `REPLAYGAIN_REFERENCE_LOUDNESS` value in LUFS;
4. `REPLAYGAIN_TRACK_GAIN`, interpreted relative to `-18 LUFS` only as a fallback.

The explicit LUFS reference wins over an unversioned track-gain tag because the latter's reference level is ambiguous. AC-3, E-AC-3, AC-4, MPEG-H/360RA, Audio Vivid, TrueHD, and MLPA can all use an available source tag through the native path. Apple Music Android itself bypasses its Sound Check path for Dolby codecs, so SDA's metadata use on those formats is an application-specific extension rather than observed Apple behavior.

There is no valid way to infer a track-specific gain for an untagged immersive file while also refusing PCM analysis and cached results. Such files start immediately at unity in Apple mode. Legacy non-Apple playback still has fixed `-12 dB` headroom on selected stereo, Audio Vivid, and MPEG-H routes; that headroom is not universal across formats and is separate from Apple Sound Check. This prevents the report from claiming a format-universal loudness match that the implementation and source metadata cannot establish.

The resulting Apple mode meets the stated startup constraints: bounded container metadata reads only, no PCM scan, no loudness-result cache, no wait for analysis, one fixed per-track gain, and no later level change from incoming PCM.
