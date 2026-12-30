# AC-4 Playback

SDA integrates the MIT-licensed MacinDecode-AC4-Core scene decoder by
SakuzyPeng. The `macindecode-ac4-bitstream` dependency and spec preparation
tools are pinned to the upstream v0.3.0 commit
`adc69b032d9aa9d6f19b96d3564e6d7df4288c7c`:
https://github.com/SakuzyPeng/MacinDecode-AC4-Core

The reference integration is MacinDecode-AC4-Player:
https://github.com/SakuzyPeng/MacinDecode-AC4-Player

## Scope

- Raw `.ac4` sync frames, including extended sizes and CRC-protected frames.
- Unencrypted MP4/M4A `ac-4` samples, framed before entering the decoder.
- Full A-JOC reconstructed object PCM, independent LFE, and OAMD events.
- Object identity is mapped from the upstream 64-bit scene ID into SDA IDs;
  these are reconstructed spatial groups, not original authoring objects.
- Coordinates already use SDA's x-right, y-front, z-up convention.
- Position, fractional gain, extent, screen/depth factors and sample ramps
  are carried into SDA's object renderer. LFE gain ramps apply to its PCM.
- Inactive or semantically incomplete upstream states are muted, matching
  the reference player's conservative handling. No position is invented.

This is not support for every AC-4 presentation. The upstream Full A-JOC
subset and AutoUnique presentation selection determine decode availability;
ambiguous presentations and unsupported forms report an error. Zone snapping,
AC-4-specific headphone modes, DRC/dialogue enhancement, and MP4 edit-list
priming compensation are not implemented. Playback uses SDA's own renderer
and HRTF configuration. It does not require Dolby Access.

IMS investigation and the requested mutually exclusive rendering paths are
tracked in [ac4-ims.md](ac4-ims.md). IMS spatial playback is not yet implemented.

SDA vendors the scene adapter and DSP crate from the original source revision
`a23965312a53d3cfb1a63cbae692a788efe46123`. The scene adapter applies an opt-in
opaque one-byte presentation tail policy, and the DSP fork raises the
reconstructed-source storage bound from 20 to 128; see
`vendor/macindecode-ac4-scene/SDA-PATCH.md` and
`vendor/macindecode-ac4-decode/SDA-PATCHES.md`. The bitstream crate remains a
pinned Git dependency.
The complete original metadata
payload is retained, strict syntax must succeed before the tail, and audio
substream/CRC validation stays strict. This is a playback compatibility policy,
not a claim that unknown metadata bytes are standard padding.

## Build

Rust 1.98 and its WASM target are selected by `packages/core/rust-toolchain.toml`.
The upstream decoder requires locally generated tables from official ETSI
documents. These downloaded documents and generated tables stay local.

```powershell
# PYTHON may specify an explicit Python 3 executable.
node scripts/prepare-ac4.mjs
node scripts/build-core.mjs
node scripts/test-adm.mjs
node scripts/verify-ac4.mjs path/to/input.mp4
```

`MACINDECODE_AC4_SPEC_DIR` can point to an existing prepared upstream `spec`
directory. Direct Cargo commands require this variable; the SDA build script
defaults it to `tmp/MacinDecode-AC4-Core/spec`. Upstream verifies SHA-256 values
for the downloaded inputs and generated tables during the build.

The verifier checks finite object PCM, continuous sample positions, event
boundaries, object declarations, movement and energy. It writes a report to
`tmp/ac4-verification/report.json`; it does not verify perceived audio quality.

## Mobile Entry Points

Android and iOS use the same `sda-core` Full A-JOC pipeline as Windows.
The mobile file picker and native compressed readers now accept raw `.ac4`
streams. For unencrypted AC-4 M4A/MP4, the existing mobile MP4 import flow
uses the shared `Mp4Demuxer` and its `ac4SyncFrame` writer, then passes the
result to the native engine with an `.ac4` display name. No system AC-4
decoder or stereo downmix is involved. The temporary file may retain the
import host's `.mhas` suffix; routing uses the explicit display name, not
that storage suffix.

Import remains chunked at 256 KiB and keeps the existing Android descriptor
lifetime and iOS prepared-queue ownership. E-AC-3 and ALAC still use their
existing paths. This does not add IMS support or expand the upstream Full
A-JOC subset described above, and does not change HRTF experiments.

```powershell
node scripts/test-mobile-ac4-import.mjs
node scripts/test-mpegh-import.mjs
node scripts/test-ios-native-queue.mjs
node scripts/test-ac4.mjs
node scripts/test/android-alac.test.cjs
```

These checks cover transport payload preservation, short/extended frame
sizes, bounded writes, failure cleanup, raw-reader wiring and existing
MPEG-H/queue/ALAC behavior. Android/iOS device playback and Full A-JOC
object-rendering parity still require rebuilt native apps and device tests.


## Programme volume balance

Full A-JOC scenes publish the shared decoder-owned `reference_loudness` capability through `scene_reference::SceneMeter`, also used by Audio Vivid object scenes. Measurement occurs during ordinary decoding, independently of HRTF, head pose, spatial enhancement and manual volume. The existing attenuation-only programme controller handles its startup, live switch and source-clock gain events. Source PCM and metadata are unchanged. This is a fixed project 7.1.4 reference policy, not a vendor loudness/DRC implementation or a claim of reference-renderer conformance. Unsupported AC-4 presentations remain unsupported; no core transport channels are relabelled as speakers or invented objects.

## Source capacity

The application source limit is 128 decoded bed/LFE/object lanes in total. AC-4 Full A-JOC, E-AC-3 JOC, MPEG-H/360RA and Audio Vivid use the same native frame routing bound. This is not a hardware-output count or a change to encoded syntax/profile limits. See `object-source-capacity-2026-10-20.md` for buffer, mapping and boundary validation.
