import HeadphoneProfileEditor from "./components/HeadphoneProfileEditor";
import { ListeningProfilePanel } from "./components/ListeningProfilePanel";
import UpmixExport from "./components/UpmixExport";
import { readObjectRendering, enableObjectRenderingDefaults } from "./object-rendering-preference";
import sharedRenderProfile from "../../mobile/ios-experiments/active.json";
import {migrateSharedHrtf, playbackHrtfSet, SHARED_HRTF_PROFILE} from "./shared-hrtf-profile";
import {LiveObjectView, LiveObjectCount, createObjectViewStore} from "./components/LiveObjectView";
import {formatAutoLayout, resolveAutoLayout, uses360RaLowerLayer} from "./auto-layout";
import {GlassRefraction} from "./components/GlassRefraction";
import SheetHeading from "./components/SheetHeading";
import { readAhead } from "./read-ahead";
import { Slider } from "./components/Slider";
import { readPlaybackMode, PLAYBACK_MODE_KEY, nextPlaylistItemId, adjacentPlaylistItemId, type PlaybackMode } from "./playbackOrder";
import {readDirectionalHrtf} from "./components/DirectionalHrtfPanel";
import NearFieldPanel, {readNearField} from "./components/NearFieldPanel";
import SourceExtentPanel, {readSourceExtent} from "./components/SourceExtentPanel";
import type { HrtfTestVisual, PhrtfParameters } from "./phrtf";
import Select from "./components/Select";
import PersonalHrtfPanel from "./components/PersonalHrtfPanel";
import PlaylistPanel from "./components/PlaylistPanel";
import OutputPanel from "./components/OutputPanel";
import {Wifi} from "lucide-react";
import RemotePanel, {RemoteClientView} from "./components/RemotePanel";
import {createMonitorPreset} from "./monitor-presets";
import {createHardwarePreset} from "./hardware-presets";
import {alignMonitorToRoom} from "./monitor-alignment";
import type {RemoteTools} from "./remote-session";
import {useRemoteSession} from "./remote-session";
import {roomListeningSettings} from "./room-listening";
import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { WindowTitlebar } from "./components/WindowTitlebar";
import { MediaPicker } from "./components/MediaPicker";
import { Box, SlidersHorizontal, AudioLines, Headphones, FileAudio, ListMusic, Orbit, Speaker, Ear, RotateCcw, ScanFace, Sun, Moon, Settings, FolderOpen, FolderPlus, Upload, X } from "lucide-react";
import { SdaLogo } from "./components/SdaLogo";
import { SdaPlayer, type BinauralRenderMetadata, type NativeRendererSink, type NativeRendererSourceDeclaration, type PlayerHealthSnapshot, type ProgramLoudnessMetadata, type VisualObject } from "@sda/player";
import {
  availableHeadphoneCompensationProfiles,
  registerLocalHeadphoneCompensation,
  setBinauralAssetLoader,
  setHeadphoneCompensationAssetLoader,
  type HeadPose,
  type LocalHeadphoneCompensationData,
  LAYOUTS,
  type LayoutId,
  type OutputMode,
  type BinauralEqBands,
  type BinauralLowFrequencyDiagnostic,
} from "@sda/renderer";
// @ts-ignore — plain JS asset served by Vite
import workletUrl from "@sda/renderer/worklet/sda-renderer.worklet.js?url";
import { type Theme } from "./components/ObjectView";
import { MiniPlayer, type TrackInfo } from "./components/MiniPlayer";
import { ObjectPanel } from "./components/ObjectPanel";
import CinemaPanel from "./components/CinemaPanel";
import MonitorPanel from "./components/MonitorPanel";
import RoomLab, {type ComparisonMode,type LayoutMemory,type RoomVisual,type RoomAudition} from "./components/RoomLab";
const RoomRayView = lazy(()=>import("./components/RoomRayView"));
import type {CinemaSettings} from "./vite-env";
import { speakerLabel, speakerPosition, WIDE_SPEAKERS } from "./speaker-labels";
import {
  quaternionAngularVelocity,
  quaternionEulerAngles,
  type HeadTrackingTelemetrySample,
  type Quaternion,
} from "./head-tracking-telemetry";
import { HeadTrackingSession } from "./head-tracking-session";

type StereoProgrammeReference = {
  nativeReference?: unknown;
  blocks: number;
  codec: string;
  sampleRate: number;
  channels: number;
  integratedLufs: number | null;
  truePeakDbtp: number | null;
};
type PlaybackSource = { kind: "file"; file: File } | { kind: "path"; path: string; version?: string };

function isFlacFile(name: string): boolean {
  return /\.flac$/i.test(name);
}

async function decodeFlac(source: PlaybackSource): Promise<AudioBuffer> {
  return decodeBrowserPcm(source);
}

/** Decode a discrete, browser-supported stream to PCM. */
async function decodeBrowserPcm(source: PlaybackSource): Promise<AudioBuffer> {
  let bytes: ArrayBuffer;
  if (source.kind === "file") {
    bytes = await source.file.arrayBuffer();
  } else {
    const desktop = window.sdaDesktop;
    if (!desktop?.openPath || !desktop.readSlice || !desktop.close) throw new Error("桌面文件读取接口不可用");
    const opened = await desktop.openPath(source.path);
    try {
      if (!Number.isSafeInteger(opened.size) || opened.size < 0) throw new Error("音频文件大小无效");
      const data = new Uint8Array(opened.size);
      for (let offset = 0; offset < opened.size; offset += FILE_CHUNK_SIZE) {
        const chunk = await desktop.readSlice(opened.id, offset, Math.min(FILE_CHUNK_SIZE, opened.size - offset));
        data.set(chunk, offset);
      }
      bytes = data.buffer;
    } finally {
      await desktop.close(opened.id);
    }
  }
  // Chromium's decoder preserves each discrete channel. Decode at the sidecar
  // clock so the native PCM path has no implicit rate conversion.
  return new OfflineAudioContext(1, 1, 48_000).decodeAudioData(bytes);
}

type HeadTrackingPlayer = {
  setHeadPose?: (pose: HeadPose) => void;
  clearHeadPose?: () => void;
};

function rendererHeadPose(pose: HeadTrackingPose): HeadPose {
  // Electron receives epoch timestamps from the local provider, whereas the
  // renderer filters against performance.now(). Timestamp at bridge receipt so
  // both sides use one monotonic clock; transport jitter is handled by smoothing.
  return {
    timestampMs: performance.now(),
    orientation: [pose.orientation.x, pose.orientation.y, pose.orientation.z, pose.orientation.w],
  };
}

interface PlaylistItem {
  id: string;
  source: PlaybackSource;
  title: string;
  identity: string;
}

// Keep each Electron worker decode turn short for object-heavy JOC streams.
// push() now waits for a worker ACK, so this also bounds renderer message bursts.
const FILE_CHUNK_SIZE = 1 << 20;
const OUTPUT_LATENCY_STORAGE_KEY = "sda-output-latency-seconds";
const BINAURAL_LOW_FREQUENCY_DIAGNOSTIC_STORAGE_KEY = "sda-binaural-low-frequency-diagnostic";
type OutputLatencySeconds = 0.1 | 0.2 | 0.3;
const DEFAULT_OUTPUT_LATENCY_SECONDS: OutputLatencySeconds = 0.1;
const HEAD_TRACKING_TELEMETRY_INTERVAL_MS = 1000 / 30;
const HEAD_TRACKING_TELEMETRY_HISTORY_MS = 6_000;
const assetUrl = (path: string): string => new URL(path, document.baseURI).toString();
const ownedArrayBuffer = (bytes: Uint8Array): ArrayBuffer => Uint8Array.from(bytes).buffer;
const isMac = typeof navigator !== "undefined"
  && (/Mac|iPhone|iPad/.test(navigator.userAgent) || document.documentElement?.dataset?.platform === "darwin");

function readOutputLatencySeconds(): OutputLatencySeconds {
  const desktopValue = window.sdaDesktop?.getOutputLatencySeconds?.();
  if (desktopValue === 0.1 || desktopValue === 0.2 || desktopValue === 0.3) return desktopValue;
  try {
    const value = Number(localStorage.getItem(OUTPUT_LATENCY_STORAGE_KEY));
    return value === 0.1 || value === 0.2 || value === 0.3 ? value : DEFAULT_OUTPUT_LATENCY_SECONDS;
  } catch {
    return DEFAULT_OUTPUT_LATENCY_SECONDS;
  }
}

function persistOutputLatencySeconds(seconds: OutputLatencySeconds): void {
  const persistDesktopValue = window.sdaDesktop?.setOutputLatencySeconds;
  if (persistDesktopValue) {
    persistDesktopValue(seconds);
    return;
  }
  try {
    localStorage.setItem(OUTPUT_LATENCY_STORAGE_KEY, String(seconds));
  } catch {
    // Private-mode or quota failures must not interfere with playback.
  }
}

function readVolumeBalanceEnabled(): boolean {
  const desktopValue = window.sdaDesktop?.getVolumeBalanceEnabled?.();
  if (typeof desktopValue === "boolean") return desktopValue;
  try {
    return localStorage.getItem("sda-volume-balance-enabled") === "true";
  } catch {
    return false;
  }
}

function persistVolumeBalanceEnabled(enabled: boolean): void {
  const persistDesktopValue = window.sdaDesktop?.setVolumeBalanceEnabled;
  if (persistDesktopValue) {
    persistDesktopValue(enabled);
    return;
  }
  try {
    localStorage.setItem("sda-volume-balance-enabled", String(enabled));
  } catch {
    // Private-mode or quota failures must not interfere with playback.
  }
}

function readBinauralLowFrequencyDiagnostic(): BinauralLowFrequencyDiagnostic {
  try {
    return localStorage.getItem(BINAURAL_LOW_FREQUENCY_DIAGNOSTIC_STORAGE_KEY) === "low-cut"
      ? "low-cut"
      : "reference";
  } catch {
    return "reference";
  }
}

function persistBinauralLowFrequencyDiagnostic(mode: BinauralLowFrequencyDiagnostic): void {
  try {
    localStorage.setItem(BINAURAL_LOW_FREQUENCY_DIAGNOSTIC_STORAGE_KEY, mode);
  } catch {
    // Persistence failures must not prevent changing the active output graph.
  }
}

/** 完整 HRTF 测量档案。每个选择只使用一个人头/受试者的完整 HRIR/BRIR 系统；
 * 不把 KU100 与 D2/Hx 的头部、耳道或房间响应做频段拼接。 */
type BinauralHead = string;
const BINAURAL_HEAD_STORAGE_KEY = "sda-binaural-head";
const sharedHrtfActive = sharedRenderProfile.id === SHARED_HRTF_PROFILE;
const defaultBinauralHead = sharedHrtfActive ? "hrtfhq" : "ku100";
/** 完整 HRTF 档案 id（KU100、D2 或 H3–H20 受试者）。 */
const BINAURAL_HEAD_IDS = [...(sharedHrtfActive ? ["hrtfhq"] : []), "ku100", "d2", ...Array.from({ length: 18 }, (_, i) => `h${i + 3}`)] as const;
function readBinauralHead(): BinauralHead {
  try {
    const v = localStorage.getItem(BINAURAL_HEAD_STORAGE_KEY);
    return v && ((BINAURAL_HEAD_IDS as readonly string[]).includes(v) || /^personal-[a-f0-9]{64}$/.test(v)) ? v : defaultBinauralHead;
  } catch {
    return defaultBinauralHead;
  }
}
/** 每个完整测量 subject 直接选择自己的 HRTF 集；禁止加载旧的 KU100+耳廓 hybrid。 */
const KU100_CALIBRATION_KEY = "sda-ku100-calibration";
function readKu100Calibration(): boolean {
  try { return localStorage.getItem(KU100_CALIBRATION_KEY) !== "0"; } catch { return true; }
}
function binauralHeadBaseUrl(head: BinauralHead, calibrated = readKu100Calibration()): string {
  return assetUrl(playbackHrtfSet(head, false, calibrated, sharedHrtfActive));
}
function nativeHrtfSetName(head: BinauralHead, dense = readDenseBinauralObjects(), calibrated = readKu100Calibration()): string {
  return playbackHrtfSet(head, dense, calibrated, sharedHrtfActive);
}
type StereoRenderMode = "original" | "dry" | "room";
function readStereoRenderMode(): StereoRenderMode {
  const value = localStorage.getItem("sda-stereo-render-mode");
  return value === "original" || value === "dry" ? value : "room";
}

/** 逐对象精确方向渲染（实验性）：对象按精确方位 VBAP 到密集球面，而不是吸附到
 *  床层扬声器环。密集 IR 集固定为 KU100（D1 校准数据，61 个测量方向）。 */
const DENSE_BINAURAL_STORAGE_KEY = "sda-dense-binaural-objects";
function readDenseBinauralObjects(): boolean {
  try {
    return localStorage.getItem(DENSE_BINAURAL_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}
function denseBinauralBaseUrl(calibrated = readKu100Calibration(), head = readBinauralHead()): string {
  return assetUrl(nativeHrtfSetName(head, true, calibrated));
}

const ALAC_STEREO_UPMIX_STORAGE_KEY = "sda-alac-stereo-upmix";
function readAlacStereoUpmixEnabled(): boolean {
  try { return localStorage.getItem(ALAC_STEREO_UPMIX_STORAGE_KEY) === "1"; }
  catch { return false; }
}
function effectiveDenseBinauralObjects(codec: string | undefined, manualDense: boolean, head: BinauralHead): boolean {
  return !head.startsWith("personal-") && (manualDense || uses360RaLowerLayer(codec));
}

function telemetryPolyline(  samples: readonly HeadTrackingTelemetrySample[],
  axis: "x" | "y" | "z",
  scale: number,
): string {
  if (samples.length === 0) return "";
  const end = samples[samples.length - 1]!.timestampMs;
  const start = end - HEAD_TRACKING_TELEMETRY_HISTORY_MS;
  return samples.map((sample) => {
    const x = Math.max(0, Math.min(288, ((sample.timestampMs - start) / HEAD_TRACKING_TELEMETRY_HISTORY_MS) * 288));
    const y = 58 - Math.max(-scale, Math.min(scale, sample[axis])) / scale * 50;
    return `${x.toFixed(1)},${y.toFixed(1)}`;
  }).join(" ");
}

function HeadTrackingTelemetryPanel({ samples, onClose, renderedPose }: { renderedPose: HeadPose | null; onClose?:()=>void; samples: readonly HeadTrackingTelemetrySample[] }) {
  const latest = samples[samples.length - 1];
  const scale = Math.max(90, Math.min(1080, Math.ceil(Math.max(
    ...samples.flatMap((sample) => [Math.abs(sample.x), Math.abs(sample.y), Math.abs(sample.z)]),
    0,
  ) / 30) * 30));

  return (
    <div className="panel float-panel head-tracking-panel desktop-sheet" aria-label="头部追踪实时数据">
      <SheetHeading title="头部追踪" onClose={onClose}/>
      <div className="telemetry-heading">
        <span className={latest ? "telemetry-live" : ""}>{latest ? "实时" : "等待数据"}</span>
      </div>
      <p className="telemetry-note">角速度由连续姿态差分计算，并非 AirPods 未公开的原始 IMU 字段。</p>
      <div className="telemetry-values" aria-live="off">
        {(["x", "y", "z"] as const).map((axis) => (
          <div key={axis} className={`telemetry-value axis-${axis}`}>
            <span>{axis.toUpperCase()}</span>
            <strong>{latest ? latest[axis].toFixed(1) : "--"}</strong>
            <small>°/s</small>
          </div>
        ))}
      </div>
      <svg className="telemetry-chart" viewBox="0 0 288 116" role="img" aria-label="最近六秒三轴角速度曲线">
        <line x1="0" y1="58" x2="288" y2="58" className="telemetry-zero" />
        <line x1="72" y1="0" x2="72" y2="116" className="telemetry-grid" />
        <line x1="144" y1="0" x2="144" y2="116" className="telemetry-grid" />
        <line x1="216" y1="0" x2="216" y2="116" className="telemetry-grid" />
        {(["x", "y", "z"] as const).map((axis) => (
          <polyline key={axis} points={telemetryPolyline(samples, axis, scale)} className={`telemetry-line axis-${axis}`} />
        ))}
      </svg>
      <div className="telemetry-scale"><span>±{scale} °/s</span><span>最近 6 秒</span></div>
      <dl className="telemetry-orientation">
        <dt>渲染角度</dt><dd>{renderedPose ? `${(2*Math.atan2(renderedPose.orientation[2],renderedPose.orientation[3])*180/Math.PI).toFixed(1)}°` : "未应用"}</dd>
        <dt>原始 Yaw</dt><dd>{latest ? `${latest.yaw.toFixed(1)}°` : "--"}</dd>
        <dt>原始 Pitch</dt><dd>{latest ? `${latest.pitch.toFixed(1)}°` : "--"}</dd>
        <dt>原始 Roll</dt><dd>{latest ? `${latest.roll.toFixed(1)}°` : "--"}</dd>
      </dl>
    </div>
  );
}

/** 完整单一测量系统：每项的头部、耳道、耳廓与 BRIR 来自同一 subject。 */
const BINAURAL_HEADS: ReadonlyArray<{ id: BinauralHead; label: string; description: string }> = [
  ...(sharedHrtfActive ? [{id: "hrtfhq", label: "SDA Spatial（默认）", description: "四个平台共用的 SDA Spatial 响应，支持逐对象定位与头部追踪"}] : []),
  { id: "ku100", label: "KU100", description: "Neumann KU100 完整校准 HRTF/BRIR" },
  { id: "d2", label: "D2 假人头", description: "SADIE II D2 完整单一测量 HRTF/BRIR" },
  ...Array.from({ length: 18 }, (_, i) => ({
    id: `h${i + 3}` as BinauralHead,
    label: `H${i + 3} 受试者`,
    description: "SADIE II 真人受试者完整单一测量 HRTF/BRIR",
  })),
];

try {
  if (window.sdaDesktop) migrateSharedHrtf(localStorage, sharedRenderProfile.id);
  localStorage.removeItem("sda-layout-level-compensation-enabled");
} catch {
  // Private-mode failures must not prevent app startup.
}

const bundledHrtfReader = window.sdaDesktop?.readBundledHrtf;
setBinauralAssetLoader(bundledHrtfReader
  ? async (assetPath) => {
      const bytes = await bundledHrtfReader(assetPath);
      return ownedArrayBuffer(bytes);
    }
  : null);

const bundledFirReader = window.sdaDesktop?.readBundledHeadphoneFir;
setHeadphoneCompensationAssetLoader(bundledFirReader
  ? async (assetPath) => {
      const bytes = await bundledFirReader(assetPath);
      return ownedArrayBuffer(bytes);
    }
  : null);

const headphoneModelName=(name:string)=>name.replace(/（AutoEq[^）]*）/g,"");
export function App() {
  const playerRef = useRef<SdaPlayer | null>(null);
  /** Retains the outgoing decoder/player until the replacement native session is ready. */
  const retiringPlayerRef = useRef<SdaPlayer | null>(null);
  const [playerReady, setPlayerReady] = useState<SdaPlayer | null>(null);
  const [mode, setMode] = useState<OutputMode>("binaural");
  const outputLayoutRestore = useRef<LayoutId | "auto" | null>(null);
  /** "auto" = 按码流内容自动检测（床标签 + 是否有动态对象）。 */
  const [layoutId, setLayoutId] = useState<LayoutId | "auto">("auto");
  /** Latest requested layout, including a selection made while sidecar/HRTF
   * setup is still awaiting. The newly created player reconciles this before
   * its decoder is allowed to submit PCM. */
  const layoutIdRef = useRef<LayoutId | "auto">("auto");
  const immersiveLayoutRef = useRef<LayoutId | "auto">("auto");
  const stereoLayoutRef = useRef<LayoutId>("2.0");
  /** 自动模式下首帧检测出的布局（用于界面回显 + 3D 视图）。 */
  const [detectedLayout, setDetectedLayout] = useState<LayoutId | null>(null);
  const [theme, setTheme] = useState<Theme>(() => {
    try { return localStorage.getItem("sda-theme") === "light" ? "light" : "dark"; }
    catch { return "dark"; }
  });
  const [mediaPicker, setMediaPicker] = useState<"files" | "folder" | null>(null);
  const [immersiveView, setImmersiveView] = useState(false);
  const [track, setTrack] = useState<TrackInfo | null>(null);
  const [binauralMetadata, setBinauralMetadata] = useState<BinauralRenderMetadata | null>(null);
  const [objects, setObjects] = useState<VisualObject[]>([]);
  const liveObjectView = useMemo(createObjectViewStore, []);
  const [soundingObjectIds, setSoundingObjectIds] = useState<ReadonlySet<number>>(new Set());
  const [diagnosticObjects, setDiagnosticObjects] = useState<VisualObject[]>([]);
  const lastDiagnosticUpdateRef = useRef(0);
  const lastVisualUiUpdateRef = useRef(0);
  const lastHealthUiUpdateRef = useRef(0);
  const lastHealthEscalationRef = useRef<PlayerHealthSnapshot["callbackGapEscalation"]>("none");
  /** 被静音的对象 id（Omniphony Studio 语义：mute 独立切换；
   *  solo = mute 其他全部对象，独奏态由"只剩一个未静音"导出）。 */
  const [mutedIds, setMutedIds] = useState<ReadonlySet<number>>(new Set());
  const [soloIds, setSoloIds] = useState<ReadonlySet<number>>(new Set());
  const [mutedSpeakerNames, setMutedSpeakerNames] = useState<ReadonlySet<string>>(new Set());
  const [soloSpeakerNames, setSoloSpeakerNames] = useState<ReadonlySet<string>>(new Set());
  const [focusedSpeakers, setFocusedSpeakers] = useState<ReadonlySet<string>>(new Set());
  const speakerControlLayout = LAYOUTS[layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId];
  const speakerMixLocked = speakerControlLayout.some(speaker => focusedSpeakers.has(speaker.name));
  const speakerFocusLocked = speakerControlLayout.some(speaker => mutedSpeakerNames.has(speaker.name) || soloSpeakerNames.has(speaker.name));
  useEffect(() => {
    // Prune unavailable speakers when the layout changes; keep the others selected.
    setFocusedSpeakers(current => {
      const next = new Set([...current].filter(name => !speakerFocusLocked && speakerControlLayout.some(speaker => speaker.name === name)));
      return next.size === current.size ? current : next;
    });
  }, [speakerControlLayout, speakerFocusLocked]);
  const toggleSpeakerFocus = useCallback((name: string) => {
    if (speakerFocusLocked) return;
    setFocusedSpeakers(current => {
      const next = new Set(current);
      if (next.has(name)) next.delete(name); else next.add(name);
      return next;
    });
  }, [speakerFocusLocked]);
  const toggleSpeakerMuteGroup = useCallback((names: readonly string[]) => {
    if (speakerMixLocked) return;
    setMutedSpeakerNames(current => {
      const next = new Set(current);
      const remove = names.every(name => current.has(name));
      for (const name of names) { if (remove) next.delete(name); else next.add(name); }
      return next;
    });
  }, [speakerMixLocked]);
  const toggleSpeakerSoloGroup = useCallback((names: readonly string[], clear = false) => {
    if (speakerMixLocked) return;
    setSoloSpeakerNames(current => {
      if (clear) return new Set();
      const next = new Set(current);
      const remove = names.every(name => current.has(name));
      for (const name of names) { if (remove) next.delete(name); else next.add(name); }
      return next;
    });
  }, [speakerMixLocked]);
  const [position, setPosition] = useState(0);
  const [duration, setDuration] = useState(0);
  const [debug, setDebug] = useState("");
  const [health, setHealth] = useState<PlayerHealthSnapshot | null>(null);
  /** Internal adaptive state, persisted before future player construction. */
  // useRef(initializer()) evaluates the initializer on every render. Reading
  // this setting uses synchronous desktop IPC, so keep it out of visual ticks.
  const [initialOutputLatencySeconds] = useState(readOutputLatencySeconds);
  const outputLatencySecondsRef = useRef<OutputLatencySeconds>(initialOutputLatencySeconds);
  /** 运行期错误只进 console，不再在页面上显示日志面板。 */
  const [errors, setErrors] = useState<string[]>([]);
  useEffect(() => { if (errors.length > 0) { const t = setTimeout(() => setErrors([]), 8000); return () => clearTimeout(t); } }, [errors]);
  const [playing, setPlaying] = useState(false);
  const [paused, setPaused] = useState(false);
  /** 暂停意图的 ref 镜像：player 还在创建中（createPlayer 未 resolve）时按暂停，
   *  playerRef 是空的、pause() 会丢 —— play() 建好 player 后按此补发。 */
  const pausedRef = useRef(false);
  const [volume, setVolume] = useState(1);
  const [balanceAnalysisProgress, setBalanceAnalysisProgress] = useState<number | null>(null);
  const [volumeBalanceEnabled, setVolumeBalanceEnabled] = useState(readVolumeBalanceEnabled);
  const [appleLoudnessEnabled,setAppleLoudnessEnabled]=useState(()=>localStorage.getItem("sda-apple-loudness-enabled")==="true");
  const [spatialBalanceEnabled, setSpatialBalanceEnabled] = useState(() => window.sdaDesktop?.getSpatialBalanceEnabled?.() ?? true);
  const [programLoudness, setProgramLoudness] = useState<ProgramLoudnessMetadata | null>(null);
  const [binauralEqBands, setBinauralEqBands] = useState<BinauralEqBands>(() => {
    const readBand = (band: keyof BinauralEqBands) => {
      const value = Number(localStorage.getItem(`sda-binaural-eq-${band}-db`));
      return Number.isFinite(value) ? Math.max(-12, Math.min(12, value)) : 0;
    };
    return { low: readBand("low"), mid: readBand("mid"), high: readBand("high") };
  });
  const [binauralLowFrequencyDiagnostic, setBinauralLowFrequencyDiagnostic] = useState<BinauralLowFrequencyDiagnostic>(readBinauralLowFrequencyDiagnostic);
  /** 完整人头/受试者 HRTF 档案。 */
  const [binauralHead, setBinauralHead] = useState<BinauralHead>(readBinauralHead);
  const [ku100Calibration, setKu100Calibration] = useState(readKu100Calibration);
  const [ku100CalibrationBusy, setKu100CalibrationBusy] = useState(false);
  /** 高解析方向集（内置 KU100、D2、H3–H20 使用各自测量）。 */
  const [denseBinauralObjects, setDenseBinauralObjects] = useState<boolean>(
    () => !readBinauralHead().startsWith("personal-") && readDenseBinauralObjects(),
  );
  /** The active stream codec is separate from the user's saved Dense preference. */
  const currentCodecRef = useRef<string | undefined>(undefined);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState("output");
  const [directObjectHrtf, setDirectObjectHrtf] = useState(readObjectRendering);
  const [stereoRenderMode, setStereoRenderMode] = useState(readStereoRenderMode);
  const [stereoRenderBusy, setStereoRenderBusy] = useState(false);
  const [alacStereoUpmixEnabled, setAlacStereoUpmixEnabled] = useState(readAlacStereoUpmixEnabled);
  const alacStereoUpmixEnabledRef = useRef(alacStereoUpmixEnabled);
  alacStereoUpmixEnabledRef.current = alacStereoUpmixEnabled;
  const [headTrackingStatus, setHeadTrackingStatus] = useState<HeadTrackingStatus | null>(null);
  /** Desktop playback is owned by the WASAPI native object renderer. */
  const [nativeRendererStatus, setNativeRendererStatus] = useState<NativeRendererStatus | null>(null);
  const [outputUnavailable, setOutputUnavailable] = useState(false);
  useEffect(() => window.sdaDesktop?.onOutputDevices?.(value => setOutputUnavailable(value.status.state === "unavailable")), []);
  const nativeRendererRunningRef = useRef(false);
  const nativeRendererSampleRef = useRef(0);
  const nativeRemoteSyncRef = useRef(false);
  const nativeRemoteWaitingRef=useRef(false);
  /** Invalidates every native sink owned by a replaced player immediately. */
  const nativeSessionEpochRef = useRef(0);
  const [nativeRendererBusy, setNativeRendererBusy] = useState(false);
  const [headTrackingHelper, setHeadTrackingHelper] = useState<HeadTrackingHelperConfiguration | null>(null);
  const [headTrackingBusy, setHeadTrackingBusy] = useState(false);
  const [headTrackingTelemetry, setHeadTrackingTelemetry] = useState<HeadTrackingTelemetrySample[]>([]);
  const headTrackingSessionRef = useRef(new HeadTrackingSession({yawMode:"yaw",sensitivity:1,smoothingMs:220,deadZoneDegrees:2.5,maxDegreesPerSecond:480}));
  const previousTelemetryPoseRef = useRef<{ orientation: Quaternion; timestampMs: number } | null>(null);
  const lastTelemetryUiUpdateRef = useRef(0);
  const [floatPanel, setFloatPanel] = useState<"export" | "remote" | "roomcalibration" | "roomlab" | "stream" | "metadata" | "binaural" | "stereo" | "cinema" | "headphone" | "headphone-editor" | "head-tracking" | "objects" | "channels" | "playlist" | "pinna" | null>(null);
  const [headphoneImportPath, setHeadphoneImportPath] = useState<string | null>(null);
  const [hrtfTestVisual,setHrtfTestVisual]=useState<HrtfTestVisual|null>(null);
  const [roomVisual,setRoomVisual]=useState<RoomVisual|null>(null);
  const [roomComparison,setRoomComparison]=useState<ComparisonMode|null>(null);
  const [roomAudition,setRoomAudition]=useState<RoomAudition>({stage:"full",matched:false});
  const comparisonGain=useRef(0);
  const comparisonRestore=useRef<{head:string;dense:boolean;calibrated:boolean;stereo:StereoRenderMode;cinema:{settings:CinemaSettings;profileId:string|null}}|null>(null);
  const [playbackMode, setPlaybackMode] = useState<PlaybackMode>(readPlaybackMode);
  const playbackModeRef = useRef(playbackMode);
  const changePlaybackMode = useCallback((mode: PlaybackMode) => {
    playbackModeRef.current = mode;
    setPlaybackMode(mode);
    try { localStorage.setItem(PLAYBACK_MODE_KEY, mode); } catch { /* Playback still works if storage is unavailable. */ }
  }, []);
  const [showAllObjects, setShowAllObjects] = useState(false);
  const [showObjectNames,setShowObjectNames]=useState(()=>{try{return localStorage.getItem("sda-object-names")==="true";}catch{return false;}});
  const [miniPlaylistOpen,setMiniPlaylistOpen]=useState(false);
  useEffect(()=>{if(floatPanel==="playlist")setMiniPlaylistOpen(false);},[floatPanel]);
  const [playlist, setPlaylist] = useState<PlaylistItem[]>([]);
  const [playlistCurrentId, setPlaylistCurrentId] = useState<string | null>(null);
  /** null = 不改写 KU100 空间化后的最终双耳信号。 */
  const [headphoneProfileId, setHeadphoneProfileId] = useState<string | null>(null);
  const [headphoneSource,setHeadphoneSource]=useState(()=>{
    const saved=localStorage.getItem("sda-headphone-simulation-source");
    return !saved||saved==="airpods-pro-3-reference"?"reference":saved;
  });
  const [headphoneProfiles, setHeadphoneProfiles] = useState(() => availableHeadphoneCompensationProfiles());
  const [profileBusy, setProfileBusy] = useState(false);
  const coverUrlRef = useRef<string | null>(null);
  const [dragOver, setDragOver] = useState(false);
  const lastSourceRef = useRef<PlaybackSource | null>(null);
  const feedRequestRef = useRef(0);
  /** 静音推送回调用的最新对象列表（避免闭包拿旧 state）。 */
  const objectsRef = useRef<VisualObject[]>([]);
  /** 当前文件名，容器没有标题元数据时给 miniplayer 兜底用。 */
  const fileNameRef = useRef<string | null>(null);
  /** A monotonically increasing token makes the most recent play request win. */
  const playRequestRef = useRef(0);
  const playlistItemSerialRef = useRef(0);
  const playlistRef = useRef<PlaylistItem[]>([]);
  const playlistCurrentIdRef = useRef<string | null>(null);
  /** Invalidates ended callbacks from an item removed/replaced mid-playback. */
  const playlistRevisionRef = useRef(0);
  const playingRef = useRef(false);
  const playRef = useRef<(source: PlaybackSource) => Promise<void>>(async () => {});
  const playPlaylistItemRef = useRef<(id: string) => void>(() => {});
  const volumeRef = useRef(volume);
  const appleLoudnessRef = useRef(appleLoudnessEnabled);appleLoudnessRef.current=appleLoudnessEnabled;
  const volumeBalanceRef = useRef(volumeBalanceEnabled);
  const binauralEqBandsRef = useRef(binauralEqBands);
  const binauralLowFrequencyDiagnosticRef = useRef(binauralLowFrequencyDiagnostic);
  volumeRef.current = volume;
  volumeBalanceRef.current = volumeBalanceEnabled;
  binauralEqBandsRef.current = binauralEqBands;
  binauralLowFrequencyDiagnosticRef.current = binauralLowFrequencyDiagnostic;
  playlistRef.current = playlist;
  playlistCurrentIdRef.current = playlistCurrentId;
  playingRef.current = playing;

  const createPlayer = useCallback(
    async (
      m: OutputMode,
      lid: LayoutId | "auto",
      isCurrent: () => boolean,
      playbackPlaylistRevision: number,
      source: PlaybackSource,
      sourceReference: StereoProgrammeReference | null = null,
      authoredSource = false,
      authoredMasterEditable = false,
    ) => {
      // Assigned right after construction; worker callbacks fire later (async).
      let createdPlayer: SdaPlayer | null = null;
      let endedHandled = false;
      let nativeSessionReady = false;
      let playbackHeadCentered = false;
      currentCodecRef.current = undefined;
      const nativeSessionEpoch = nativeSessionEpochRef.current;
      const isNativeSessionCurrent = () => nativeSessionEpochRef.current === nativeSessionEpoch && isCurrent();
      const ownsNativeSession = () => nativeSessionReady && isNativeSessionCurrent();
      const desktop = window.sdaDesktop;
      if (!desktop?.startNativeRenderer || !desktop.getNativeRendererStatus || !desktop.nativeRendererHrtf) {
        throw new Error("SDA Desktop native renderer is required for audio playback");
      }
      let nativeStatus = await desktop.getNativeRendererStatus();
      if (!nativeStatus.running) await desktop.startNativeRenderer();
      if (!isNativeSessionCurrent()) throw new Error("native renderer replacement session expired");
      // Silence and discard the previous session before potentially expensive
      // HRTF/room initialization. A reloaded UI has no old player to dispose.
      const resetQueued = await desktop.nativeRendererReset?.(0);
      if (resetQueued !== true) throw new Error("native renderer could not reset the replacement session");
      if (!isNativeSessionCurrent()) throw new Error("native renderer replacement session expired");
      const hrtfQueued = await desktop.nativeRendererHrtf(nativeHrtfSetName(readBinauralHead()), 0.04);
      if(desktop.nativeRendererComparisonGain && !await desktop.nativeRendererComparisonGain(comparisonGain.current))throw new Error("参考电平设置失败");
      if (desktop.getCinemaSettings && desktop.nativeRendererCinema) {
        const cinema = await desktop.getCinemaSettings();
        if (!await desktop.nativeRendererCinema(cinema.settings, cinema.profileId)) throw new Error("影院设置未被原生渲染器接受");
      }
      if (!await desktop.nativeRendererStereoMode?.(readStereoRenderMode())) {
        throw new Error("请重启 Electron 以加载立体声对照接口");
      }
      if (desktop.nativeRendererDirectionalHrtf && !await desktop.nativeRendererDirectionalHrtf(readDirectionalHrtf())) throw new Error("连续方向设置恢复失败");
      if (desktop.nativeRendererNearField && !await desktop.nativeRendererNearField(readNearField())) throw new Error("近场设置恢复失败");
      if (desktop.nativeRendererSourceExtent && !await desktop.nativeRendererSourceExtent(readSourceExtent())) throw new Error("声源范围设置恢复失败");
      if (!await desktop.nativeRendererObjectRendering?.(readObjectRendering())) {
        throw new Error("逐对象 HRTF 设置未被原生渲染器接受");
      }
      if (desktop.nativeRendererBinauralEnabled && !await desktop.nativeRendererBinauralEnabled(m !== "stereo")) throw new Error("空间音频输出模式未被接受");
      if (!hrtfQueued) throw new Error("native renderer could not queue the selected complete HRTF set");
      if (!isNativeSessionCurrent()) throw new Error("native renderer replacement session expired");
      // Configuration is ready; only this replacement may submit new sources.
      nativeSessionReady = true;
      nativeRendererRunningRef.current = true;
      nativeRendererSampleRef.current = 0;
      setNativeRendererStatus({ ...nativeStatus, running: true, hrtfReady: true, samplePos: 0 });
      // All desktop PCM, source lifecycle, object events, and pose updates are
      // serialized through the WASAPI sidecar. A frame resolves only after its
      // full codec batch was accepted by the native ring.
      let nativeCommandChain: Promise<void> = Promise.resolve();
      const enqueueNative = <T,>(
        label: string,
        operation: () => T | Promise<T>,
        rejectFalse = true,
      ): Promise<T> => {
        const result = nativeCommandChain.then(async () => {
          if (!ownsNativeSession()) throw new Error(`native sidecar session expired before ${label}`);
          const value = await operation();
          if (!ownsNativeSession()) throw new Error(`native sidecar session expired during ${label}`);
          if (rejectFalse && (value as unknown) === false) {
            throw new Error(`native sidecar rejected ${label}`);
          }
          return value;
        });
        // A failed operation rejects its caller but must not permanently poison
        // the serial transport: a later source declaration may repair the state.
        nativeCommandChain = result.then(() => undefined, () => undefined);
        return result;
      };
      const nativeSourceAcks = new Map<string, Promise<void>>();
      const nativeSourceDeclarations = new Map<string, NativeRendererSourceDeclaration>();
      const nativeSourceKey = (source: NativeRendererSourceDeclaration) =>
        `${source.id}|${source.bedLabel ?? "object"}`;
      const nativeRendererSink: NativeRendererSink | undefined = desktop?.nativeRendererSource && desktop.nativeRendererFrame
        ? {
            addSource: async (source) => {
              if (!ownsNativeSession()) throw new Error("native renderer session unavailable");
              const key = nativeSourceKey(source);
              nativeSourceDeclarations.set(source.id, source);
              const known = nativeSourceAcks.get(key);
              if (known) return known;
              const declared = enqueueNative(
                `addSource ${source.id}@${source.atSample}`,
                () => desktop.nativeRendererSource!(source),
              ).then(() => {});
              nativeSourceAcks.set(key, declared);
              try {
                await declared;
              } catch (error) {
                if (nativeSourceAcks.get(key) === declared) nativeSourceAcks.delete(key);
                throw error;
              }
            },
            removeSource: async (id, atSample) => {
              if (!ownsNativeSession()) return;
              for (const key of nativeSourceAcks.keys()) {
                if (key.startsWith(`${id}|`)) nativeSourceAcks.delete(key);
              }
              nativeSourceDeclarations.delete(id);
              await enqueueNative(`removeSource ${id}@${atSample}`, () => desktop.nativeRendererRemoveSource?.(id, atSample));
            },
            setMuted: async (id, muted, atSample) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`setMuted ${id}=${muted}`, () => desktop.nativeRendererMuted?.(id, muted, atSample));
            },
            setLfeMuted: async (muted) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`setLfeMuted=${muted}`, () => desktop.nativeRendererLfeMuted?.(muted));
            },
            setSpeakerMutes: async (names, focus) => {
              if (!ownsNativeSession()) return;
              if (!desktop.nativeRendererSpeakerMutes) throw new Error("请重启 Electron 以加载音箱控制接口");
              await enqueueNative("setSpeakerMutes", () => desktop.nativeRendererSpeakerMutes!(names, focus));
            },
            setVolume: async (volume) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`setVolume=${volume}`, () => desktop.nativeRendererVolume?.(volume));
            },
            setAppleLoudness: async (enabled) => {
              if (!ownsNativeSession()) return;
              if(!desktop.nativeRendererAppleLoudness)throw new Error("请重启 Electron 以加载对齐 Apple 响度接口");
              await enqueueNative("setAppleLoudness",()=>desktop.nativeRendererAppleLoudness!(enabled));
            },
            setProgramEnabled: async (enabled) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`setProgramEnabled=${enabled}`, () => desktop.nativeRendererProgramEnabled?.(enabled));
            },
            setDownmixTrims: async (updates) => {
              if (!ownsNativeSession()) return;
              if (!desktop.nativeRendererDownmixTrims) throw new Error("请重启 Electron 以加载 Dolby downmix trim 接口");
              await enqueueNative("setDownmixTrims", () => desktop.nativeRendererDownmixTrims!(updates));
            },
            setProgramGainDb: async (gainDb, atSample) => {
              if (!ownsNativeSession()) return;
              const gain = gainDb === null || !Number.isFinite(gainDb)
                ? 1
                : Math.pow(10, Math.max(-60, Math.min(60, gainDb)) / 20);
              await enqueueNative(
                `setProgramGain=${gain}@${atSample ?? "now"}`,
                () => desktop.nativeRendererProgramGain?.(gain, atSample),
              );
            },
            setBinauralEq: async (bands, lowCut) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(
                `setBinauralEq low=${bands.low} mid=${bands.mid} high=${bands.high} lowCut=${lowCut}`,
                () => desktop.nativeRendererBinauralEq?.(bands, lowCut),
              );
            },
            setHeadphoneProfile: async (id) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(
                `setHeadphoneProfile=${id ?? "bypass"}`,
                () => desktop.nativeRendererHeadphoneProfile?.(id),
              );
            },
            setLayout: async (layout) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`setLayout=${layout}`, () => desktop.nativeRendererLayout?.(layout));
            },
            setProgramCodec: async (codec) => {
              if (!ownsNativeSession()) return;
              if (!desktop.nativeRendererProgramCodec) return;
              await enqueueNative(`setProgramCodec=${codec}`, () => desktop.nativeRendererProgramCodec!(codec));
            },
            events: async (events) => {
              if (!ownsNativeSession()) throw new Error("native renderer session unavailable");
              await enqueueNative(`objectEvents (${events.length})`, () => desktop.nativeRendererEvents?.(events));
            },
            frameWithEvents: async (samplePos, entries, events, sources) => {
              if (!ownsNativeSession()) throw new Error("native renderer session unavailable");
              // Initial/new source declarations still receive metadata first. In
              // steady state, metadata and PCM share one native queue item/ACK.
              const changed = sources.some(source => !nativeSourceAcks.has(nativeSourceKey(source)));
              if (changed) {
                if (events.length) await nativeRendererSink!.events(events);
                await Promise.all(sources.map(source => nativeRendererSink!.addSource(source)));
              }
              let result = await enqueueNative(`frame+metadata @${samplePos}`,
                () => desktop.nativeRendererFrame!(samplePos, entries, changed ? [] : events), false);
              if (!result.accepted && /unknown source|source ring capacity/i.test(result.reason ?? "")) {
                // Preserve the ordinary frame path's recovery after a sidecar
                // reset invalidates previously acknowledged declarations.
                for (const source of sources) nativeSourceAcks.delete(nativeSourceKey(source));
                if (events.length) await nativeRendererSink!.events(events);
                await Promise.all(sources.map(source => nativeRendererSink!.addSource(source)));
                result = await enqueueNative(`frame+metadata retry @${samplePos}`,
                  () => desktop.nativeRendererFrame!(samplePos, entries, []), false);
              }
              return result;
            },
            frame: async (samplePos, entries) => {
              if (!ownsNativeSession()) return { accepted: false, samples: 0, reason: "native renderer session unavailable" };
              let result = await enqueueNative(
                `frame @${samplePos} (${entries.length} sources)`,
                () => desktop.nativeRendererFrame!(samplePos, entries),
                false,
              );
              // A stale player cleanup or sidecar reset can remove sources after
              // their declaration promise was cached. Re-declare and retry this
              // exact codec batch once instead of dropping the current track.
              if (!result.accepted && /unknown source/i.test(result.reason ?? "")) {
                for (const entry of entries) {
                  for (const key of nativeSourceAcks.keys()) {
                    if (key.startsWith(`${entry.id}|`)) nativeSourceAcks.delete(key);
                  }
                }
                for (const entry of entries) {
                  const source = nativeSourceDeclarations.get(entry.id) ?? { id: entry.id, atSample: samplePos };
                  await nativeRendererSink!.addSource(source);
                }
                result = await enqueueNative(
                  `frame retry @${samplePos} (${entries.length} sources)`,
                  () => desktop.nativeRendererFrame!(samplePos, entries),
                  false,
                );
              }
              return result;
            },
            reset: async (origin) => {
              if (!ownsNativeSession()) return;
              await enqueueNative(`reset ${origin}`, () => desktop.nativeRendererReset?.(origin));
              nativeSourceAcks.clear();
              nativeSourceDeclarations.clear();
            },
            setHeadPose: (pose) => {
              if (ownsNativeSession() && playbackHeadCentered) void enqueueNative("headPose", () => desktop.nativeRendererPose?.(pose.orientation)).catch((error) => {
                console.warn("[SDA] native head pose rejected:", error);
              });
            },
            clearHeadPose: () => {
              if (ownsNativeSession()) void enqueueNative("clearHeadPose", () => desktop.nativeRendererClearPose?.()).catch((error) => {
                console.warn("[SDA] native clear head pose rejected:", error);
              });
            },
            startAt: async (origin) => {
              if (!ownsNativeSession()) return false;
              try {
                await enqueueNative(`startAt ${origin}`, async () => {
                  // Reset at execution time, after queued decoding/configuration,
                  // and keep live poses gated until start is acknowledged.
                  if (!playbackHeadCentered) {
                    headTrackingSessionRef.current.beginPlayback();
                    if (!await desktop.nativeRendererClearPose?.()) throw new Error("head pose reset rejected");
                  }
                  const accepted = await desktop.nativeRendererStartAt?.(origin) ?? false;
                  if (accepted) playbackHeadCentered = true;
                  return accepted;
                });
                return true;
              } catch (error) {
                console.warn("[SDA] native startAt rejected:", error);
                return false;
              }
            },
            pause: async (paused) => {
              if (!ownsNativeSession()) return false;
              try {
                await enqueueNative(`pause=${paused}`, () => desktop.nativeRendererPause?.(paused) ?? false);
                return true;
              } catch (error) {
                console.warn("[SDA] native pause rejected:", error);
                return false;
              }
            },
            getConsumedSamples: () => nativeRendererSampleRef.current,
            getPrebufferSeconds: () => nativeRemoteSyncRef.current?8:4,
            endAt:sample=>desktop.nativeRendererEnd?.(sample),
            onConsumedSamples: (callback) => desktop.onNativeRendererStatus?.((status) => {
              const samplePos = status.samplePos;
              if (!ownsNativeSession() || !status.running || typeof samplePos !== "number" || !Number.isSafeInteger(samplePos)) return;
              nativeRendererSampleRef.current = samplePos;
              callback(samplePos);
            }),
            onObjectActivity: (callback) => desktop.onNativeRendererObjectActivity?.((activity) => {
              if (!ownsNativeSession() || !Array.isArray(activity?.ids)) return;
              callback(activity.ids);
            }),
          }
        : undefined;
      const nativeFilePath = source?.kind === "path" ? source.path : source?.kind === "file" ? desktop.localFilePath?.(source.file) : undefined;
      const nativeFileCapable = !!desktop.nativeFileCommand && !!desktop.onNativeFileState && (await desktop.getNativeRendererStatus?.())?.nativeFilePlaybackSupported === true;
      const nativeFileReady = nativeFileCapable && !!nativeFilePath && (await desktop.nativeFileProbe?.(nativeFilePath))?.supported === true;
      const player = new SdaPlayer({
        onOutputLatencyRecommendation: (seconds) => {
          if (!isCurrent()) return;
          persistOutputLatencySeconds(seconds);
          outputLatencySecondsRef.current = seconds;
        },
        onTrack: (t) => {
          if (!isCurrent()) return;
          currentCodecRef.current = t.codec;
          if(t.codec!=="sdar"){
          const head = readBinauralHead();
          const effectiveDense = effectiveDenseBinauralObjects(t.codec, readDenseBinauralObjects(), head);
          // 360RA's three lower speakers sit below ear level. The ordinary set
          // has no negative-elevation measurements, so use the same subject's
          // dense measured grid for this stream only. Do not rewrite objects.
          void Promise.all([
            enqueueNative(`setHrtf ${effectiveDense ? "dense" : "standard"} for ${t.codec}`,
              () => desktop.nativeRendererHrtf?.(nativeHrtfSetName(head, effectiveDense), 0.04) ?? false),
            createdPlayer?.setDenseBinauralObjects(effectiveDense, denseBinauralBaseUrl(readKu100Calibration(), head)),
          ]).catch((error) => {
            if (isCurrent()) setErrors((prev) => [...prev, `360RA HRTF 配置失败: ${String(error)}`]);
          });
          const formatLayout = formatAutoLayout(t.codec);
          const keep360Layout = formatLayout === "360RA-13"
            && (layoutIdRef.current === "360RA-13" || layoutIdRef.current === "22.2");
          if (!keep360Layout && (formatLayout || t.codec === "flac" || layoutIdRef.current === "360RA-13" || layoutIdRef.current === "22.2")) {
            layoutIdRef.current = "auto";
            immersiveLayoutRef.current = "auto";
            setLayoutId("auto");
            setDetectedLayout(formatLayout ?? null);
            createdPlayer?.setAutoLayout();
          }
          }
          if (coverUrlRef.current) URL.revokeObjectURL(coverUrlRef.current);
          const coverUrl = t.coverArt
            ? URL.createObjectURL(new Blob([ownedArrayBuffer(t.coverArt.bytes)], { type: t.coverArt.mimeType }))
            : undefined;
          coverUrlRef.current = coverUrl ?? null;
          setTrack({ ...t, coverUrl, title: t.title ?? fileNameRef.current ?? undefined });
          setProgramLoudness(null);
          // This reference belongs only to this playback. No stored loudness
          // is read or written, including when balance is toggled later.
          if (!createdPlayer?.usesNativeFilePlayback && sourceReference && sourceReference.codec === t.codec && (t.codec === "av3a" || t.channels === 2 && sourceReference.sampleRate === t.sampleRate)) {
            createdPlayer?.setMeasuredLoudness(sourceReference.integratedLufs, sourceReference.truePeakDbtp, t.codec === "av3a");
          }
        },
        onBalanceAnalysis: progress => { if (isCurrent()) setBalanceAnalysisProgress(progress); },
        onDecodedFormat: ({ rawBedLabels, bedLabels, objectChannels, stereoSource, upmixed }) => {
          if (!isCurrent()) return;
          setTrack((current) => current && { ...current, rawBedLabels, bedLabels, objectChannels, stereoSource, upmixed });
          const stereo = stereoSource && !upmixed;
          const current = layoutIdRef.current;
          const stereoLayout = current === "2.0" || current === "2.1";
          // Queue layout changes before this decoded frame's PCM is submitted.
          if (stereo && !stereoLayout) {
            immersiveLayoutRef.current = current;
            const next = stereoLayoutRef.current;
            layoutIdRef.current = next;
            setLayoutId(next);
            setDetectedLayout(null);
            createdPlayer?.setLayout(LAYOUTS[next]);
          } else if (!stereo && stereoLayout) {
            stereoLayoutRef.current = current;
            const next = immersiveLayoutRef.current;
            layoutIdRef.current = next;
            setLayoutId(next);
            if (next === "auto") {
              createdPlayer?.setAutoLayout();
              // setAutoLayout resolves using the current codec as well as bed labels.
            } else {
              setDetectedLayout(null);
              createdPlayer?.setLayout(LAYOUTS[next]);
            }
          }
        },
        onBinauralMetadata: (metadata) => {
          if (isCurrent()) setBinauralMetadata(metadata);
        },
        onVisualState: (objs, t, sounding) => {
          if (!isCurrent()) return;
          objectsRef.current = objs;
          // Deliver positions at the player's 30 Hz display cadence. Keep
          // diagnostic text/list work at 5 Hz so it does not compete with 3D.
          const now = performance.now();
          if (!playingRef.current || pausedRef.current || t === 0 || now - lastVisualUiUpdateRef.current >= 30) {
            lastVisualUiUpdateRef.current = now;
            liveObjectView.publish(objs, sounding, t);
            if (t === 0 || t - lastDiagnosticUpdateRef.current >= 0.2) {
              lastDiagnosticUpdateRef.current = t;
              setObjects(objs);
              setSoundingObjectIds(sounding);
              setDiagnosticObjects(objs);
              setProgramLoudness(playerRef.current?.programLoudnessInfo() ?? null);
              setPosition(t);
              const p = playerRef.current;
              setDuration(p?.durationSeconds() ?? 0);
              setDebug(p ? `#${p.id} 已解码 ${p.durationSeconds().toFixed(1)}s / 播放头 ${t.toFixed(1)}s` : "");
            }
          }
        },
        onHealth: (snapshot) => {
          if (!isCurrent()) return;
          const now = performance.now();
          const escalationChanged = snapshot.callbackGapEscalation !== lastHealthEscalationRef.current;
          if (!escalationChanged && now - lastHealthUiUpdateRef.current < 250) return;
          lastHealthUiUpdateRef.current = now;
          lastHealthEscalationRef.current = snapshot.callbackGapEscalation;
          setHealth(snapshot);
        },
        onError: (message) => {
          if (!isCurrent()) return;
          console.warn(`[SDA] ${message}`);
          setErrors((prev) => [...prev.slice(-19), message]);
        },
        onEnded: () => {
          // A queue edit or playback request invalidates the old item's
          // completion so it cannot advance a replacement/cleared playlist.
          if (endedHandled || !isCurrent() || playlistRevisionRef.current !== playbackPlaylistRevision) return;
          endedHandled = true;
          const nextId = nextPlaylistItemId(playlistRef.current, playlistCurrentIdRef.current, playbackModeRef.current);
          if (nextId) playPlaylistItemRef.current(nextId);
          else {
            playingRef.current = false;
            setPlaying(false);
          }
        },
        onPlaybackReady: () => {
          if (isCurrent()) {
            endedHandled = false;
            if (!pausedRef.current) {playingRef.current=true;setPlaying(true);}
            setPosition(playerRef.current?.positionSeconds() ?? 0);
          }
        },
      }, {
        authoredSource,authoredMasterEditable,
        initialOutputLatencySeconds: outputLatencySecondsRef.current,
        denseBinauralObjects: !readBinauralHead().startsWith("personal-") && readDenseBinauralObjects(),
        denseBinauralBaseUrl: denseBinauralBaseUrl(),
        outputBackend: "native-sidecar",
        nativeRendererSink: nativeRendererSink!,
        nativeFileBridge: nativeFileReady ? {
          command: command => command.action === "close" ? desktop.nativeFileCommand!(command) : enqueueNative(`native file ${String(command.action)}`, () => desktop.nativeFileCommand!(command)),
          onState: callback => desktop.onNativeFileState!(callback),
        } : undefined,
        nativeFileMeasurement: sourceReference?.nativeReference ?? (sourceReference ? { integratedLufs: sourceReference.integratedLufs, truePeakDbtp: sourceReference.truePeakDbtp, blocks: sourceReference.blocks } : undefined),
        // KU100 stays at the room origin while world-locked sources are viewed
        // through the inverse head rotation. Apple-like feel: 1:1 rotation, a
        // few hundred ms of damping, and a dead zone that swallows tremor — the
        // drift fixes made the old 1.5x amplification read as hypersensitive.
        headPoseStabilized: true,
        headPose: {
          yawMode: "yaw",
          sensitivity: 1,
          smoothingMs: 220,
          deadZoneDegrees: 2.5,
          maxDegreesPerSecond: 480,
          updateHz: 120,
        },
      });
      createdPlayer = player;
      player.setObjectRenderingEnabled(readObjectRendering());
      player.setAlacStereoUpmixEnabled(alacStereoUpmixEnabledRef.current);
      const fallbackLayout = lid === "auto" ? LAYOUTS["7.1.4"] : LAYOUTS[lid];
      const resolver = (labels: readonly string[], hasDynamics: boolean, codec?: string) => {
        const id = resolveAutoLayout(labels, hasDynamics, codec, alacStereoUpmixEnabledRef.current);
        if (isCurrent()) setDetectedLayout(id);
        return LAYOUTS[id];
      };
      await player.init(
        m,
        workletUrl,
        fallbackLayout,
        binauralHeadBaseUrl(readBinauralHead()),
        resolver,
        lid === "auto",
      );
      const requestedLayout = layoutIdRef.current;
      if (requestedLayout !== lid) {
        if (requestedLayout === "auto") player.setAutoLayout();
        else player.setLayout(LAYOUTS[requestedLayout]);
      }
      if (!isCurrent()) {
        await player.dispose();
        return null;
      }
      const latestHeadPose = headTrackingSessionRef.current.sample();
      if (latestHeadPose) player.setHeadPose(latestHeadPose);
      player.setVolume(volumeRef.current);
      player.setAppleLoudness(appleLoudnessRef.current);player.setVolumeBalance(volumeBalanceRef.current);
      player.setBinauralEqBands(binauralEqBandsRef.current);
      player.setBinauralLowFrequencyDiagnostic(binauralLowFrequencyDiagnosticRef.current);
      return player;
    },
    [],
  );

  useEffect(
    () => () => {
      // Invalidate a player still awaiting sidecar/HRTF setup before disposing
      // published instances. This prevents a dev remount from reviving a stale
      // session after the component has gone away.
      playRequestRef.current++;
      void window.sdaDesktop?.cancelStereoLoudness?.();
      void window.sdaDesktop?.closeAuthoredFile?.();
      nativeSessionEpochRef.current++;
      playingRef.current = false;
      if (coverUrlRef.current) URL.revokeObjectURL(coverUrlRef.current);
      void playerRef.current?.dispose();
      if (retiringPlayerRef.current !== playerRef.current) void retiringPlayerRef.current?.dispose();
      setPlayerReady(null);
    },
    [],
  );

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try { localStorage.setItem("sda-theme", theme); } catch { /* Storage may be unavailable. */ }
  }, [theme]);

  useEffect(() => {
    if (headTrackingStatus?.running) return;
    headTrackingSessionRef.current.clear();
    previousTelemetryPoseRef.current = null;
    lastTelemetryUiUpdateRef.current = 0;
    setHeadTrackingTelemetry([]);
    setFloatPanel((panel) => panel === "head-tracking" ? null : panel);
  }, [headTrackingStatus?.running]);

  useEffect(() => {
    const desktop = window.sdaDesktop;
    if (!desktop?.getHeadTrackingStatus) return;
    const applyTrackingStatus = (status: HeadTrackingStatus) => {
      setHeadTrackingStatus(status);
      if (!status.running) {
        headTrackingSessionRef.current.clear();
        playerRef.current?.clearHeadPose();
      }
    };
    void desktop.getHeadTrackingStatus().then(applyTrackingStatus).catch((error) => {
      console.warn("[SDA] 读取头部追踪状态失败:", error);
    });
    void desktop.getHeadTrackingHelper?.().then(setHeadTrackingHelper).catch((error) => {
      console.warn("[SDA] 读取头追 helper 配置失败:", error);
    });
    const stopStatus = desktop.onHeadTrackingStatus?.(applyTrackingStatus);
    const applyPose = (pose: HeadTrackingPose) => {
      headTrackingSessionRef.current.update(rendererHeadPose(pose));
      const timestampMs = performance.now();
      const orientation: Quaternion = [pose.orientation.x, pose.orientation.y, pose.orientation.z, pose.orientation.w];
      const previous = previousTelemetryPoseRef.current;
      previousTelemetryPoseRef.current = { orientation, timestampMs };
      if (!previous || timestampMs - lastTelemetryUiUpdateRef.current < HEAD_TRACKING_TELEMETRY_INTERVAL_MS) return;
      lastTelemetryUiUpdateRef.current = timestampMs;
      const angularVelocity = quaternionAngularVelocity(previous.orientation, orientation, timestampMs - previous.timestampMs);
      const angles = quaternionEulerAngles(orientation);
      const sample: HeadTrackingTelemetrySample = { timestampMs, ...angularVelocity, ...angles };
      setHeadTrackingTelemetry((history) => [
        ...history.filter((entry) => timestampMs - entry.timestampMs <= HEAD_TRACKING_TELEMETRY_HISTORY_MS),
        sample,
      ]);
    };
    const stopPose = desktop.onHeadTrackingPose?.(applyPose);
    let hadPose=false;
    const poseTimer=setInterval(()=>{
      const pose=headTrackingSessionRef.current.sample();
      if(pose) playerRef.current?.setHeadPose(pose);
      else if(hadPose) playerRef.current?.clearHeadPose();
      hadPose=!!pose;
    },20);
    const stopRecenter = desktop.onHeadTrackingRecenter?.((pose) => {
      const player = playerRef.current as (SdaPlayer & HeadTrackingPlayer) | null;
      const headPose = pose
        ? headTrackingSessionRef.current.recenter(rendererHeadPose(pose))
        : headTrackingSessionRef.current.recenter();
      if (headPose) {
        // Drop the renderer-local reference before installing the session-level
        // identity; otherwise a previous per-renderer recenter is applied twice.
        player?.clearHeadPose?.();
        player?.setHeadPose?.(headPose);
      }
    });
    return () => {
      stopStatus?.();
      stopPose?.();
      clearInterval(poseTimer);
      stopRecenter?.();
    };
  }, []);

  useEffect(() => {
    const desktop = window.sdaDesktop;
    if (!desktop?.getNativeRendererStatus) return;
    const applyNativeRendererStatus = (next: NativeRendererStatus) => {
      // Playback needs each 100 ms sample position to keep the native PCM
      // producer ahead of the DAC. The visible UI only needs state changes;
      // storing every sample here re-rendered the entire Three.js interface
      // ten times per second and competed with remote-desktop video encoding.
      nativeRendererRunningRef.current = next.running === true;
      if (typeof next.samplePos === "number" && Number.isSafeInteger(next.samplePos)) {
        nativeRendererSampleRef.current = next.samplePos;
      }
      nativeRemoteSyncRef.current = next.remoteSynchronized === true;
      nativeRemoteWaitingRef.current = next.remoteSyncWaiting === true;
      setNativeRendererStatus((previous) => {
        if (
          previous?.running === next.running &&
          previous.referenceMix === next.referenceMix &&
          previous.outputActive === next.outputActive &&
          previous.hrtfReady === next.hrtfReady &&
          previous.directionalHrtf === next.directionalHrtf &&
          previous.programCodecSupported === next.programCodecSupported &&
          previous.rendererRevision === next.rendererRevision &&
          previous.spatialEnhancementEnabled === next.spatialEnhancementEnabled &&
          previous.programEnabled === next.programEnabled &&
          previous.programGainDb === next.programGainDb &&
          previous.programmeOutputMakeupDb === next.programmeOutputMakeupDb &&
          previous.remoteSynchronized === next.remoteSynchronized &&
          previous.remoteSyncWaiting === next.remoteSyncWaiting
        ) return previous;
        return next;
      });
    };
    void desktop.getNativeRendererStatus().then(applyNativeRendererStatus).catch((error) => {
      console.warn("[SDA] 读取 native renderer 状态失败:", error);
    });
    return desktop.onNativeRendererStatus?.(applyNativeRendererStatus);
  }, []);

  useEffect(() => {
    const desktop = window.sdaDesktop;
    if (!desktop?.listHeadphoneProfiles || !desktop.readHeadphoneProfile) return;
    void desktop.listHeadphoneProfiles()
      .then(async (manifests) => {
        const entries = await Promise.all(manifests.map(async (profile) => {
          const data = await desktop.readHeadphoneProfile!(profile.id);
          return {
            profile: data.profile,
            leftFir: ownedArrayBuffer(data.leftFir),
            rightFir: ownedArrayBuffer(data.rightFir),
          } satisfies LocalHeadphoneCompensationData;
        }));
        for (const entry of entries) registerLocalHeadphoneCompensation(entry);
        setHeadphoneProfiles(availableHeadphoneCompensationProfiles());
        const saved=localStorage.getItem("sda-headphone-simulation-target");
        if(saved&&availableHeadphoneCompensationProfiles().some(p=>p.id===saved))void changeHeadphoneCompensation(saved);
        else localStorage.removeItem("sda-headphone-simulation-target");
      })
      .catch((error) => setErrors((prev) => [...prev, `加载本地耳机档案失败: ${String(error)}`]));
  }, []);

  const selectHeadTrackingHelper = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (!desktop?.selectHeadTrackingHelper) return;
    setHeadTrackingBusy(true);
    try {
      setHeadTrackingHelper(await desktop.selectHeadTrackingHelper());
      if (desktop.getHeadTrackingStatus) setHeadTrackingStatus(await desktop.getHeadTrackingStatus());
    } catch (error) {
      console.warn("[SDA] 选择头追 helper 失败:", error);
      setErrors((prev) => [...prev, `选择头追 helper 失败: ${String(error)}`]);
    } finally {
      setHeadTrackingBusy(false);
    }
  }, []);

  const useBundledHeadTrackingHelper = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (!desktop?.useBundledHeadTrackingHelper) return;
    setHeadTrackingBusy(true);
    try {
      setHeadTrackingHelper(await desktop.useBundledHeadTrackingHelper());
      if (desktop.getHeadTrackingStatus) setHeadTrackingStatus(await desktop.getHeadTrackingStatus());
    } catch (error) {
      console.warn("[SDA] 切换内置头追 helper 失败:", error);
      setErrors((prev) => [...prev, `切换内置头追 helper 失败: ${String(error)}`]);
    } finally {
      setHeadTrackingBusy(false);
    }
  }, []);

  const setHeadTrackingRunning = useCallback(async (running: boolean) => {
    const desktop = window.sdaDesktop;
    const operation = running ? desktop?.startHeadTracking : desktop?.stopHeadTracking;
    if (!operation) return;
    setHeadTrackingBusy(true);
    try {
      setHeadTrackingStatus(await operation());
      if (!running) {
        const player = playerRef.current as (SdaPlayer & HeadTrackingPlayer) | null;
        player?.clearHeadPose?.();
        headTrackingSessionRef.current.clear();
        previousTelemetryPoseRef.current = null;
        lastTelemetryUiUpdateRef.current = 0;
        setHeadTrackingTelemetry([]);
        setFloatPanel((panel) => panel === "head-tracking" ? null : panel);
      }
    } catch (error) {
      console.warn("[SDA] 头部追踪切换失败:", error);
      setErrors((prev) => [...prev, `头部追踪切换失败: ${String(error)}`]);
    } finally {
      setHeadTrackingBusy(false);
    }
  }, []);

  const toggleNativeRenderer = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (!desktop?.startNativeRenderer || !desktop.stopNativeRenderer) return;
    setNativeRendererBusy(true);
    try {
      const next = nativeRendererStatus?.running
        ? await desktop.stopNativeRenderer()
        : await desktop.startNativeRenderer();
      if (next.running) {
        const effectiveDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, binauralHead);
        await desktop.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead, effectiveDense, ku100Calibration), 0.04);
      }
      if (next.running && desktop.getCinemaSettings && desktop.nativeRendererCinema) {
        const cinema = await desktop.getCinemaSettings();
        if (!await desktop.nativeRendererCinema(cinema.settings, cinema.profileId)) throw new Error("影院设置恢复失败");
      }
      if (next.running && !await desktop.nativeRendererStereoMode?.(readStereoRenderMode())) {
        throw new Error("原生渲染器未接受立体声处理设置");
      }
      if (next.running && desktop.nativeRendererDirectionalHrtf && !await desktop.nativeRendererDirectionalHrtf(readDirectionalHrtf())) throw new Error("连续方向设置恢复失败");
      if (next.running && desktop.nativeRendererNearField && !await desktop.nativeRendererNearField(readNearField())) throw new Error("近场设置恢复失败");
      if (next.running && desktop.nativeRendererSourceExtent && !await desktop.nativeRendererSourceExtent(readSourceExtent())) throw new Error("声源范围设置恢复失败");
      if (next.running && desktop.nativeRendererBinauralEnabled && !await desktop.nativeRendererBinauralEnabled(playerRef.current?.outputMode !== "stereo")) throw new Error("输出模式恢复失败");
      if (next.running && !await desktop.nativeRendererObjectRendering?.(readObjectRendering())) {
        throw new Error("逐对象 HRTF 设置未被原生渲染器接受");
      }
      setNativeRendererStatus(next);
    } catch (error) {
      console.warn("[SDA] native renderer 切换失败:", error);
      setErrors((prev) => [...prev, `native renderer 切换失败: ${String(error)}`]);
    } finally {
      setNativeRendererBusy(false);
    }
  }, [nativeRendererStatus?.running]);

  const changeStereoRenderMode = async (next: StereoRenderMode) => {
    if (stereoRenderBusy) return;
    setStereoRenderBusy(true);
    try {
      const desktop = window.sdaDesktop;
      const status = await desktop?.getNativeRendererStatus?.();
      if (status?.running && !await desktop?.nativeRendererStereoMode?.(next)) {
        throw new Error("原生渲染器未接受立体声处理设置，请确认 Electron 已重启");
      }
      localStorage.setItem("sda-stereo-render-mode", next);
      setStereoRenderMode(next);
    } catch (error) {
      setErrors(prev => [...prev, `立体声处理切换失败: ${String(error)}`]);
    } finally { setStereoRenderBusy(false); }
  };

  const changeAlacStereoUpmix = (enabled: boolean) => {
    alacStereoUpmixEnabledRef.current = enabled;
    try { localStorage.setItem(ALAC_STEREO_UPMIX_STORAGE_KEY, enabled ? "1" : "0"); } catch { /* Playback remains usable without storage. */ }
    setAlacStereoUpmixEnabled(enabled);
    const player = playerRef.current;
    player?.setAlacStereoUpmixEnabled(enabled);
    if (enabled) {
      layoutIdRef.current = "auto";
      immersiveLayoutRef.current = "auto";
      setLayoutId("auto");
      setDetectedLayout("7.1.4");
      player?.setAutoLayout();
      return;
    }
    layoutIdRef.current = "2.0";
    stereoLayoutRef.current = "2.0";
    setLayoutId("2.0");
    setDetectedLayout(null);
    player?.setLayout(LAYOUTS["2.0"], false);
  };

  const recenterHeadTracking = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (!desktop?.recenterHeadTracking) return;
    setHeadTrackingBusy(true);
    try {
      // The main process broadcasts the pose + recenter event to every window.
      // Do not apply the returned pose a second time: smoothing would otherwise
      // make a multi-window provider recenter inconsistently.
      await desktop.recenterHeadTracking();
    } catch (error) {
      console.warn("[SDA] 头部追踪重置失败:", error);
      setErrors((prev) => [...prev, `头部追踪重置失败: ${String(error)}`]);
    } finally {
      setHeadTrackingBusy(false);
    }
  }, []);

  const importHeadphoneProfile = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (!desktop?.importHeadphoneProfile) return;
    setProfileBusy(true);
    try {
      const data = await desktop.importHeadphoneProfile();
      if (!data) return;
      registerLocalHeadphoneCompensation({
        profile: data.profile,
        leftFir: ownedArrayBuffer(data.leftFir),
        rightFir: ownedArrayBuffer(data.rightFir),
      });
      setHeadphoneProfiles(availableHeadphoneCompensationProfiles());
    } catch (error) {
      setErrors((prev) => [...prev, `导入耳机档案失败: ${String(error)}`]);
    } finally {
      setProfileBusy(false);
    }
  }, []);

  /** solo 非空时，未独奏对象全部视为静音；独奏对象仍尊重手动静音（mute 优先）。 */
  const effectiveMutedIds = useMemo(() => {
    if (soloIds.size === 0) return mutedIds;
    const next = new Set<number>();
    for (const object of objects) {
      if (!soloIds.has(object.id) || mutedIds.has(object.id)) next.add(object.id);
    }
    return next;
  }, [soloIds, mutedIds, objects]);

  const outputSpeakers = LAYOUTS[layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId];
  const [speakerGroup, setSpeakerGroup] = useState<"all" | "top" | "front" | "rear">("all");
  const filteredSpeakers = outputSpeakers.filter(speaker => {
    if (speakerGroup === "all") return true;
    if (speakerGroup === "top") return !speaker.isLfe && speaker.elevation > 0;
    if (speaker.elevation > 0 && !speaker.isLfe) return false;
    if (speaker.isLfe) return speakerGroup === "front";
    const azimuth = Math.abs(((speaker.azimuth + 540) % 360) - 180);
    return speakerGroup === "front" ? azimuth <= 90 : azimuth > 90;
  });
  const activeSpeakerSolo = outputSpeakers.some(speaker => soloSpeakerNames.has(speaker.name));
  const activeSpeakerFocus = useMemo(() => new Set([...focusedSpeakers].filter(name => outputSpeakers.some(speaker => speaker.name === name))), [focusedSpeakers, outputSpeakers]);
  const effectiveSpeakerMutes = useMemo(() => new Set(outputSpeakers
    .filter(speaker => mutedSpeakerNames.has(speaker.name) || (activeSpeakerSolo && !soloSpeakerNames.has(speaker.name)))
    .map(speaker => speaker.name)), [outputSpeakers, mutedSpeakerNames, soloSpeakerNames, activeSpeakerSolo]);
  useEffect(() => {
    playerReady?.syncSpeakerMutes(effectiveSpeakerMutes, activeSpeakerFocus);
  }, [playerReady, effectiveSpeakerMutes, activeSpeakerFocus]);

  // React state and worker frames are asynchronous. Keep the player's durable
  // mute set synchronized whenever either the active player or the UI set changes.
  useEffect(() => {
    playerReady?.syncObjectMutes(effectiveMutedIds);
  }, [playerReady, effectiveMutedIds]);

  /** 把整组静音状态推到播放器（新建播放器后也要重放一遍）。 */
  const applyMutes = useCallback((muted: ReadonlySet<number>) => {
    const player = playerRef.current;
    console.log(
      `[SDA] applyMutes: 静音集=[${[...muted].join(",")}] 面板对象=[${objectsRef.current
        .map((o) => o.id)
        .join(",")}] player=${player ? `#${player.id}` : "无"}`,
    );
    player?.syncObjectMutes(muted);
  }, []);

  /** 手动静音（M）：与 solo 独立；对象被 solo 时仍可手动静音它。 */
  const toggleMute = useCallback(
    (id: number) => {
      const nextMuted = new Set(mutedIds);
      if (nextMuted.has(id)) nextMuted.delete(id);
      else nextMuted.add(id);
      setMutedIds(nextMuted);
      const effective = soloIds.size === 0
        ? nextMuted
        : new Set(objectsRef.current
            .filter((object) => !soloIds.has(object.id) || nextMuted.has(object.id))
            .map((object) => object.id));
      applyMutes(effective);
    },
    [mutedIds, soloIds, applyMutes],
  );

  /**
   * 多对象 solo（S）：点击切换单个对象的独奏；Ctrl/Cmd+点击任意 S 取消全部独奏。
   * solo 不是独立状态，而是"静音其他全部"的快捷方式。
   */
  const toggleSolo = useCallback(
    (id: number, clearAll = false) => {
      const nextSolo = new Set(soloIds);
      if (clearAll) nextSolo.clear();
      else if (nextSolo.has(id)) nextSolo.delete(id);
      else nextSolo.add(id);
      setSoloIds(nextSolo);
      const effective = nextSolo.size === 0
        ? mutedIds
        : new Set(objectsRef.current
            .filter((object) => !nextSolo.has(object.id) || mutedIds.has(object.id))
            .map((object) => object.id));
      applyMutes(effective);
    },
    [soloIds, mutedIds, applyMutes],
  );

  const play = useCallback(
    async (source: PlaybackSource) => {
      const feedRequest = ++feedRequestRef.current;
      const request = ++playRequestRef.current;
      void window.sdaDesktop?.cancelStereoLoudness?.();
      void window.sdaDesktop?.closeAuthoredFile?.();
      // Claim playback before any await. The preload can synchronously drain a
      // burst of open-file events, and every later append must see this request
      // as active instead of constructing another player/session.
      playingRef.current = true;
      setPlaying(true);
      nativeSessionEpochRef.current++;
      const playbackPlaylistRevision = playlistRevisionRef.current;
      const isCurrent = () => playRequestRef.current === request;
      // The old decoder must stop before the new native session resets to clock
      // zero. Its sink is already invalidated above, but terminating it here also
      // prevents stale decoded frames from consuming queue/pump capacity.
      const previous = playerRef.current;
      if (previous) {
        playerRef.current = null;
        retiringPlayerRef.current = null;
        await previous.dispose();
      }
      setPlayerReady(null);
      if (!isCurrent()) return;
      if((await window.sdaDesktop?.getNativeRendererStatus?.())?.running)await window.sdaDesktop?.nativeRendererPause?.(true);
      if(!isCurrent())return;
      setErrors([]);
      setBalanceAnalysisProgress(null);
      setTrack(null);
      setBinauralMetadata(null);
      objectsRef.current = [];
      setObjects([]);
      liveObjectView.publish([], new Set());
      setSoundingObjectIds(new Set());
      setDiagnosticObjects([]);
      lastDiagnosticUpdateRef.current = 0;
      lastVisualUiUpdateRef.current = 0;
      setPosition(0);
      setDuration(0);
      setHealth(null);
      setDetectedLayout(null);
      setPaused(false);
      pausedRef.current = false;
      lastSourceRef.current = source;
      const sourceName = source.kind === "file"
        ? source.file.name
        : source.path.split(/[\\/]/).pop() ?? source.path;
      fileNameRef.current = sourceName.replace(/\.[^.]+$/, "");
      try {
        const desktop = window.sdaDesktop;
        let sourceReference: StereoProgrammeReference | null = null;
        const localPath = source.kind === "path" ? source.path : desktop?.localFilePath?.(source.file);
        const authored=localPath?await desktop?.probeAuthoredFile?.(localPath):null;
        if(!isCurrent())return;
        if (localPath && !authored && desktop?.analyzeStereoLoudness) {
          const unsubscribe = desktop.onStereoLoudnessProgress?.(progress => {
            if (isCurrent()) setBalanceAnalysisProgress(progress);
          });
          setBalanceAnalysisProgress(0);
          try {
            // Measure the original stereo programme once, before either dry or
            // upmixed PCM can start. Keep the same fixed gain even if balance
            // is enabled later; a quiet intro must not become the whole reference.
            const measured = await desktop.analyzeStereoLoudness(localPath);
            if (!isCurrent()) return;
            sourceReference = measured;
          } finally {
            unsubscribe?.();
            if (isCurrent()) setBalanceAnalysisProgress(null);
          }
        }
        // Build privately first. A stale request never gets to replace or dispose
        // the active player published by a newer request.
        const player = await createPlayer(mode, layoutId, isCurrent, playbackPlaylistRevision, source, sourceReference, !!authored, authored?.kind==="wav-master");
        if (!player || !isCurrent()) return;
        playerRef.current = player;
        setPlayerReady(player);
        if (!isCurrent()) {
          if (playerRef.current === player) playerRef.current = null;
          await player.dispose();
          return;
        }
        player.setVolume(volumeRef.current);
        player.setAppleLoudness(appleLoudnessRef.current);player.setVolumeBalance(volumeBalanceRef.current);
        player.setBinauralEqBands(binauralEqBandsRef.current);
        player.setBinauralLowFrequencyDiagnostic(binauralLowFrequencyDiagnostic);
        player.setHeadphoneCompensation(headphoneProfileId);
        applyMutes(effectiveMutedIds); // 恢复静音/solo 状态（新播放器默认全不静音）
        const outgoing = retiringPlayerRef.current;
        if (outgoing && outgoing !== player) {
          retiringPlayerRef.current = null;
          await outgoing.dispose();
          // A newer request now owns this player as its outgoing context.
          if (!isCurrent()) return;
        }
        if (!isCurrent() || playerRef.current !== player || feedRequest !== feedRequestRef.current) return;
        // 建 player 期间用户已按暂停：补发暂停意图
        if (pausedRef.current) void player.pause();
        if (player.usesNativeFilePlayback && localPath) {
          if(authored?.kind==="wav-master"){
            if(!desktop?.openAuthoredFile||!desktop.closeAuthoredFile||!desktop.setAuthoredFileCinema)throw Error("母版编辑接口不可用");
            const target=layoutIdRef.current==="auto"?"7.1.4":layoutIdRef.current;
            const opened=await desktop.openAuthoredFile(localPath,["2.0","2.1"].includes(target)?"7.1.4":target);
            if(!isCurrent()||playerRef.current!==player){await desktop.closeAuthoredFile(opened.id);return;}
            player.attachNativeAuthoredEditor({close:()=>desktop.closeAuthoredFile!(opened.id),shouldResume:()=>!pausedRef.current&&isCurrent(),setCinema:(settings,profileId)=>desktop.setAuthoredFileCinema!(opened.id,settings as CinemaSettings,profileId)});
          }
          await player.playNativeFile(localPath);
        } else if(authored&&localPath&&desktop?.openAuthoredFile&&desktop.pullAuthoredFile&&desktop.closeAuthoredFile){
          const target=layoutIdRef.current==="auto"?"7.1.4":layoutIdRef.current;
          const opened=await desktop.openAuthoredFile(localPath,["2.0","2.1"].includes(target)?"7.1.4":target);
          if(!isCurrent()||playerRef.current!==player){await desktop.closeAuthoredFile(opened.id);return;}
          await player.playAuthoredPcm({frames:opened.frames,inputRate:opened.inputRate,labels:opened.labels,lossless:opened.lossless,summary:opened.summary,coverArt:opened.coverArt,
            read:()=>desktop.pullAuthoredFile!(opened.id),close:()=>desktop.closeAuthoredFile!(opened.id),setLayout:layout=>desktop.setAuthoredFileLayout!(opened.id,layout),shouldResume:()=>!pausedRef.current&&isCurrent(),setCinema:(settings,profileId)=>{if(!desktop.setAuthoredFileCinema)throw Error("请重启桌面版加载母版编辑接口");return desktop.setAuthoredFileCinema(opened.id,settings as CinemaSettings,profileId);}});
        } else if (isFlacFile(sourceName)) {
          await player.playDecodedPcm(await decodeFlac(source), "flac");
        } else if (source.kind === "file") {
          await player.playFile(source.file, "auto");
        } else {
          const desktop = window.sdaDesktop;
          if (!desktop?.openPath || !desktop.readSlice || !desktop.close) {
            throw new Error("桌面文件读取接口不可用");
          }
          const opened = await desktop.openPath(source.path);
          source.version = `${opened.size}:${opened.mtimeMs ?? Date.now()}`;
          try {
            if (!isCurrent() || playerRef.current !== player || feedRequest !== feedRequestRef.current) return;
            const readSlice = desktop.readSlice;
            await player.prepareFileStream((offset, length) => readSlice(opened.id, offset, length), opened.size, "auto");
            if (!isCurrent() || playerRef.current !== player || feedRequest !== feedRequestRef.current) return;
            for await (const chunk of readAhead(opened.size, FILE_CHUNK_SIZE,
              (offset, length) => readSlice(opened.id, offset, length))) {
              if (!isCurrent() || playerRef.current !== player || feedRequest !== feedRequestRef.current) return;
              await player.push(chunk);
            }
            if (isCurrent() && playerRef.current === player && feedRequest === feedRequestRef.current) player.end();
          } finally {
            await desktop.close(opened.id);
          }
        }
      } catch (e) {
        if (!isCurrent() || feedRequest !== feedRequestRef.current) return;
        const outgoing = retiringPlayerRef.current;
        retiringPlayerRef.current = null;
        if (outgoing) await outgoing.dispose().catch(() => {});
        setErrors((prev) => [...prev, String(e)]);
        playingRef.current = false;
        setPlaying(false);
      }
    },
    [createPlayer, mode, layoutId, volume, volumeBalanceEnabled, binauralLowFrequencyDiagnostic, headphoneProfileId, applyMutes, effectiveMutedIds],
  );
  playRef.current = play;

  const claimPlayback = (origin: "local"|"remote") => window.sdaDesktop?.remoteSession?.("playbackOrigin",origin) ?? Promise.resolve();
  const playPlaylistItem = useCallback(async (id: string, origin?: "local"|"remote") => {
    const item = playlistRef.current.find((candidate) => candidate.id === id);
    if (!item) return;
    if(origin)await claimPlayback(origin);
    playlistCurrentIdRef.current = id;
    setPlaylistCurrentId(id);
    void play(item.source);
  }, [play]);
  playPlaylistItemRef.current = playPlaylistItem;

  const appendToPlaylist = useCallback((sources: readonly PlaybackSource[], origin: "local"|"remote" = "local") => {
    const existing = playlistRef.current;
    const identities = new Set(existing.map((item) => item.identity));
    const additions: PlaylistItem[] = [];
    for (const source of sources) {
      const identity = source.kind === "path"
        ? `path:${source.path.toLowerCase()}`
        : `file:${source.file.name}:${source.file.size}:${source.file.lastModified}`;
      if (identities.has(identity)) continue;
      identities.add(identity);
      const title = source.kind === "path"
        ? source.path.split(/[\\/]/).pop() ?? source.path
        : source.file.name;
      additions.push({ id: `playlist-${++playlistItemSerialRef.current}`, source, title, identity });
    }
    if (additions.length === 0) return;
    const next = [...existing, ...additions];
    playlistRef.current = next;
    setPlaylist(next);
    const firstAddition = additions[0];
    if (
      firstAddition &&
      (!playlistCurrentIdRef.current || (!playingRef.current && !pausedRef.current))
    ) void claimPlayback(origin).then(()=>playPlaylistItemRef.current(firstAddition.id)).catch(error=>setErrors(prev=>[...prev,String(error)]));
  }, []);

  useEffect(() => window.sdaDesktop?.onOpenFile?.((path) => {
    if (/\.sdaheadphone$/i.test(path)) { setHeadphoneImportPath(path); setFloatPanel("headphone-editor"); return; }
    appendToPlaylist([{ kind: "path", path }]);
  }), [appendToPlaylist]);

  const onDrop = useCallback(
    (e: React.DragEvent) => {
      e.preventDefault();
      setDragOver(false);
      const files=[...e.dataTransfer.files];
      const profiles=files.filter(file=>/\.sdaheadphone$/i.test(file.name));
      if(profiles[0] && window.sdaDesktop?.localFilePath){setHeadphoneImportPath(window.sdaDesktop.localFilePath(profiles[0]));setFloatPanel("headphone-editor");}
      appendToPlaylist(files.filter(file=>!/\.sdaheadphone$/i.test(file.name)).map(file=>({kind:"file",file})));
    },
    [appendToPlaylist],
  );

  /** 播放中 → 暂停；暂停中 → 继续；已播完 → 重播（macOS 播放键行为）。
   *  UI 状态立即切换（乐观更新），不等 suspend/resume 的 promise —
   *  某些环境下这些 promise 不 resolve，会表现为按钮"没反应"。 */
  const togglePlay = useCallback(async () => {
    const player = playerRef.current;
    if (playing && !paused) {
      pausedRef.current = true;
      setPaused(true);
      void player?.pause();
    } else if (paused) {
      await claimPlayback("local");
      pausedRef.current = false;
      setPaused(false);
      void player?.resume();
    } else if (lastSourceRef.current) {
      await claimPlayback("local");
      void play(lastSourceRef.current);
    }
  }, [playing, paused, play]);

  const changeOutputMode = useCallback((next: OutputMode) => {
    const apply = async () => {
      const api = window.sdaDesktop;
      if ((await api?.getNativeRendererStatus?.())?.running && !await api?.nativeRendererBinauralEnabled?.(next !== "stereo")) {
        setErrors(previous => [...previous, "原生渲染器未接受输出模式，请更新后重试"]);
        return;
      }
      if (next === "stereo" && outputLayoutRestore.current === null) outputLayoutRestore.current = layoutId;
      playerRef.current?.setOutputMode(next);
      if (next === "stereo" && layoutId !== "2.0" && layoutId !== "2.1") {
        layoutIdRef.current = "2.0";
        setLayoutId("2.0");
        setDetectedLayout(null);
        playerRef.current?.setLayout(LAYOUTS["2.0"]);
      } else if (next !== "stereo" && outputLayoutRestore.current !== null) {
        const restore = outputLayoutRestore.current;
        outputLayoutRestore.current = null;
        layoutIdRef.current = restore;
        setLayoutId(restore);
        if (restore === "auto") playerRef.current?.setAutoLayout();
        else playerRef.current?.setLayout(LAYOUTS[restore]);
      }
      setMode(next);
    };
    void apply().catch(error => setErrors(previous => [...previous, String(error)]));
  }, [layoutId]);

  const changeLayout = useCallback((next: LayoutId | "auto") => {
    if (next === "2.0" || next === "2.1") stereoLayoutRef.current = next;
    else immersiveLayoutRef.current = next;
    layoutIdRef.current = next;
    setLayoutId(next);
    if (next === "auto") {
      playerRef.current?.setAutoLayout();
      return;
    }
    setDetectedLayout(null);
    playerRef.current?.setLayout(LAYOUTS[next]);
  }, []);

  const changeVolume = useCallback((v: number) => {
    setVolume(v);
    playerRef.current?.setVolume(v);
  }, []);

  const recallLayoutMemory=(memory:LayoutMemory)=>{
    if(!memory||!(memory.layout in LAYOUTS))throw new Error("布局记忆无效");
    if(stereoProgram&&memory.layout!=="2.0"&&memory.layout!=="2.1")throw new Error("当前为立体声节目，不能载入多声道布局");
    const names=new Set(LAYOUTS[memory.layout as LayoutId].map(s=>s.name));
    const read=(list:unknown)=>{if(!Array.isArray(list)||list.some(v=>typeof v!=="string"))throw new Error("声道记忆无效");return new Set(list.filter(v=>names.has(v)));};
    const muted=read(memory.muted),solo=read(memory.solo),focus=read(memory.focus);
    if(focus.size&&(muted.size||solo.size))throw new Error("布局记忆中的聚焦与静音/Solo 冲突");
    changeLayout(memory.layout as LayoutId);setMutedSpeakerNames(muted);setSoloSpeakerNames(solo);setFocusedSpeakers(focus);
  };
  const restoreRoomComparison=async()=>{
    const saved=comparisonRestore.current;if(!saved)return;
    const api=window.sdaDesktop;
    const currentMonitor=(await api?.getCinemaSettings?.())?.settings.monitor;
    if(!(await api?.getNativeRendererStatus?.())?.running)await api?.startNativeRenderer?.();
    if(!await api?.nativeRendererHrtf?.(nativeHrtfSetName(saved.head,saved.dense,saved.calibrated),.04)
      ||!await api?.nativeRendererCinema?.({...saved.cinema.settings,monitor:currentMonitor??saved.cinema.settings.monitor},saved.cinema.profileId)
      ||!await api?.nativeRendererStereoMode?.(saved.stereo)
      ||!await api?.nativeRendererComparisonGain?.(0))throw new Error("对照设置恢复失败");
    await playerRef.current?.setBinauralHead(binauralHeadBaseUrl(saved.head,saved.calibrated));
    await playerRef.current?.setDenseBinauralObjects(saved.dense,denseBinauralBaseUrl(saved.calibrated,saved.head));
    localStorage.setItem(BINAURAL_HEAD_STORAGE_KEY,saved.head);localStorage.setItem(DENSE_BINAURAL_STORAGE_KEY,saved.dense?"1":"0");
    localStorage.setItem(KU100_CALIBRATION_KEY,saved.calibrated?"1":"0");localStorage.setItem("sda-stereo-render-mode",saved.stereo);
    setBinauralHead(saved.head);setDenseBinauralObjects(saved.dense);setKu100Calibration(saved.calibrated);setStereoRenderMode(saved.stereo);
    comparisonGain.current=0;comparisonRestore.current=null;setRoomComparison(null);
    localStorage.removeItem("sda-room-comparison-backup");
  };
  const disableRoomPreset=async()=>{
    const api=window.sdaDesktop;
    if(!api?.getCinemaSettings)throw new Error("需要新版 Electron");
    if(roomComparison!==null)await restoreRoomComparison();
    if(!(await api.getNativeRendererStatus?.())?.running)await api.startNativeRenderer?.();
    const current=await api.getCinemaSettings();
    if(!await api.nativeRendererCinema?.({...current.settings,enabled:false},current.profileId))throw new Error("取消房间应用失败");
  };
  const applyRoomPreset=async(roomId:string)=>{
    const api=window.sdaDesktop;
    if(playerRef.current?.isAuthoredSource){if(!playerRef.current.isEditableAuthoredMaster)throw Error("只有 WAV 母版允许换房间");const current=await api?.getCinemaSettings?.();if(!current||!await api?.nativeRendererCinema?.(roomListeningSettings(current.settings),roomId))throw Error("母版房间未被接受");setRoomAudition(v=>({...v,profileId:roomId,stage:"full"}));return;}
    if(!api?.getCinemaSettings)throw new Error("需要新版 Electron");
    if(roomComparison!==null)await restoreRoomComparison();
    if(!(await api.getNativeRendererStatus?.())?.running)await api.startNativeRenderer?.();
    if(!await api.nativeRendererLayout?.((layoutId==="auto"?detectedLayout??"7.1.4":layoutId) as LayoutId))throw new Error("房间布局设置失败");
    const effectiveDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, binauralHead);
    if(!await api.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,effectiveDense,ku100Calibration),.04))throw new Error("HRTF 未就绪");
    const current=await api.getCinemaSettings();
    if(!await api.nativeRendererCinema?.(roomListeningSettings(current.settings),roomId))throw new Error("房间档案未被接受");
    setRoomAudition(v=>({...v,profileId:roomId,stage:"full"}));
  };
  const applyRoomComparison=async(next:ComparisonMode,gainDb:number,roomId:string,stage:RoomAudition["stage"]="full",receiverProfile?:string)=>{
    if(playerRef.current?.isAuthoredSource)throw Error("文件混音不使用普通源对照；WAV 母版可在房间与校准页面编辑");
    const api=window.sdaDesktop;if(!api?.getCinemaSettings)throw new Error("需要新版 Electron");
    if(!comparisonRestore.current)comparisonRestore.current={head:binauralHead,dense:denseBinauralObjects,calibrated:ku100Calibration,stereo:stereoRenderMode,cinema:await api.getCinemaSettings()};
    localStorage.setItem("sda-room-comparison-backup",JSON.stringify(comparisonRestore.current));
    try{
      if(!(await api.getNativeRendererStatus?.())?.running)await api.startNativeRenderer?.();
      if(!await api.nativeRendererLayout?.((layoutId==="auto"?detectedLayout??"7.1.4":layoutId) as LayoutId))throw new Error("对照布局设置失败");
      const hq=receiverProfile==="apple-hrtfhq-542-v1";
      const head:BinauralHead=hq?"hrtfhq":"ku100",calibrated=next!=="raw",dense=hq;
      if(next==="hrtfhq"&&!hq)throw new Error("选择新版 SDA Spatial 房间后再对照");
      if(!await api.nativeRendererHrtf?.(nativeHrtfSetName(head,dense,calibrated),.04))throw new Error("HRTF 对照切换失败");
      const settings:CinemaSettings={monitor:(await api.getCinemaSettings()).settings.monitor,enabled:true,reflectionMode:next==="hrtfhq"?"direct":stage,directDb:0,earlyDb:0,lateDb:0,earlyMs:50,bassEnabled:false,crossoverHz:80,bassDb:0,speakers:{}};
      if(!await api.nativeRendererCinema?.(settings,hq||next==="room"?roomId:null)||!await api.nativeRendererComparisonGain?.(gainDb)||!await api.nativeRendererStereoMode?.("room"))throw new Error("房间对照设置失败");
      await playerRef.current?.setBinauralHead(binauralHeadBaseUrl(head,calibrated));await playerRef.current?.setDenseBinauralObjects(dense,denseBinauralBaseUrl(calibrated,head));
      localStorage.setItem(BINAURAL_HEAD_STORAGE_KEY,head);localStorage.setItem(DENSE_BINAURAL_STORAGE_KEY,dense?"1":"0");localStorage.setItem(KU100_CALIBRATION_KEY,calibrated?"1":"0");localStorage.setItem("sda-stereo-render-mode","room");
      setBinauralHead(head);setDenseBinauralObjects(dense);setKu100Calibration(calibrated);setStereoRenderMode("room");
      comparisonGain.current=gainDb;setRoomComparison(next);
    }catch(error){await restoreRoomComparison();throw error;}
  };
  useEffect(()=>{
    const stored=localStorage.getItem("sda-room-comparison-backup");
    if(stored){try{comparisonRestore.current=JSON.parse(stored);void restoreRoomComparison().catch(e=>setErrors(v=>[...v,`恢复对照前设置失败: ${String(e)}`]));}catch(e){setErrors(v=>[...v,String(e)]);}}
  },[]);

  const changeSpatialBalance = useCallback(async (enabled: boolean) => {
    try {
      if (!await window.sdaDesktop?.nativeRendererSpatialBalance?.(enabled)) throw new Error("空间平衡设置未被接受");
      setSpatialBalanceEnabled(enabled);
    } catch (error) { setErrors((previous) => [...previous, String(error)]); }
  }, []);

  const changeAppleLoudness=useCallback((enabled:boolean)=>{
    if(!volumeBalanceRef.current)return;
    setAppleLoudnessEnabled(enabled);localStorage.setItem("sda-apple-loudness-enabled",String(enabled));
    playerRef.current?.setAppleLoudness(enabled);
  },[]);

  const changeVolumeBalance = useCallback((enabled: boolean) => {
    setVolumeBalanceEnabled(enabled);
    persistVolumeBalanceEnabled(enabled);
    playerRef.current?.setVolumeBalance(enabled);
  }, []);

  const changeBinauralEqBand = useCallback((band: keyof BinauralEqBands, db: number) => {
    const next = { ...binauralEqBands, [band]: Math.max(-12, Math.min(12, db)) };
    setBinauralEqBands(next);
    localStorage.setItem(`sda-binaural-eq-${band}-db`, String(next[band]));
    localStorage.removeItem("sda-headphone-accommodations-enabled");
    localStorage.removeItem("sda-headphone-accommodations-tone");
    localStorage.removeItem("sda-headphone-accommodations-soft-sound-db");
    playerRef.current?.setBinauralEqBands(next);
  }, [binauralEqBands]);

  const [headphoneSwitchBusy,setHeadphoneSwitchBusy]=useState(false);
  const [audioSettingsRevision,setAudioSettingsRevision]=useState(0);
  useEffect(()=>window.sdaDesktop?.onRoomLayoutApplied?.(({profileId})=>{
    setRoomAudition(v=>({...v,profileId}));setAudioSettingsRevision(v=>v+1);
  }),[]);
  const changeHeadphoneCompensation = async (id: string, source=headphoneSource) => {
    if(headphoneSwitchBusy)return;
    setHeadphoneSwitchBusy(true);
    const next = id || null;
    try {
    const api=window.sdaDesktop;
    if(next&&roomComparison!==null)await restoreRoomComparison();
    if(!(await api?.getNativeRendererStatus?.())?.running) {
      await api?.startNativeRenderer?.();
      const effectiveDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, binauralHead);
      if(!await api?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,effectiveDense,ku100Calibration),.04))throw new Error("HRTF 未就绪");
    }
    if(!await api?.nativeRendererHeadphoneProfile?.(next,source))throw new Error("耳机模拟切换失败");
    setHeadphoneSource(source);localStorage.setItem("sda-headphone-simulation-source",source);
    setHeadphoneProfileId(next);
    if (next) localStorage.setItem("sda-headphone-simulation-target", next);
    else localStorage.removeItem("sda-headphone-simulation-target");
    playerRef.current?.setHeadphoneCompensation(next);
    } catch(error) {setErrors(v=>[...v,String(error)]);}
    finally {setAudioSettingsRevision(v=>v+1);setHeadphoneSwitchBusy(false);}
  };

  const changeBinauralLowFrequencyDiagnostic = useCallback((next: BinauralLowFrequencyDiagnostic) => {
    persistBinauralLowFrequencyDiagnostic(next);
    setBinauralLowFrequencyDiagnostic(next);
    playerRef.current?.setBinauralLowFrequencyDiagnostic(next);
  }, []);

  const changeBinauralHead = async (next: BinauralHead) => {
    try { await applyPersonalHrtf(next); }
    catch (error) { setErrors(prev=>[...prev,`HRTF 切换失败: ${String(error)}`]); }
  };

  const [personalHrtfBusy,setPersonalHrtfBusy] = useState(false);
  const applyPersonalHrtfInternal = async (next: string) => {
    if (!(BINAURAL_HEAD_IDS as readonly string[]).includes(next) && !/^personal-[a-f0-9]{64}$/.test(next)) throw new Error("未知 HRTF 档案");

    const previous = binauralHead;
    const nextManualDense = next === "hrtfhq" || (!next.startsWith("personal-") && denseBinauralObjects);
    const nextDense = effectiveDenseBinauralObjects(currentCodecRef.current, nextManualDense, next);
    const previousDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, previous);
    const api = window.sdaDesktop;
    if (api) {
      if (!(await api.getNativeRendererStatus?.())?.running) {
        if (!await api.startNativeRenderer?.()) throw new Error("原生渲染器启动失败");
      }
      if (!await api.nativeRendererHrtf?.(nativeHrtfSetName(next, nextDense), .04)) {
        if (!await api.nativeRendererHrtf?.(nativeHrtfSetName(previous, previousDense), .04)) throw new Error("个人 HRTF 切换失败，原档案恢复也失败，请重试");
        throw new Error("原生渲染器未接受个人 HRTF，已恢复原档案");
      }
    }
    const previousDirectional = readDirectionalHrtf();
    try {
      if (next === "hrtfhq" && api) {
        if (!await api.nativeRendererObjectRendering?.(true)) {
          throw new Error("原生渲染器未接受共享 SDA Spatial 配置");
        }
      }
      await playerRef.current?.setDenseBinauralObjects(nextDense,denseBinauralBaseUrl(ku100Calibration,next));
      await playerRef.current?.setBinauralHead(binauralHeadBaseUrl(next));
    } catch (error) {
      if (next === "hrtfhq") {
        await api?.nativeRendererObjectHrtf?.(directObjectHrtf);
        await api?.nativeRendererDirectionalHrtf?.(previousDirectional);
      }
      await api?.nativeRendererHrtf?.(nativeHrtfSetName(previous, previousDense), .04);
      await playerRef.current?.setBinauralHead(binauralHeadBaseUrl(previous));
      await playerRef.current?.setDenseBinauralObjects(previousDense, denseBinauralBaseUrl());
      throw error;
    }
    if (next === "hrtfhq") {
      localStorage.setItem("sda-direct-object-hrtf", "true");
      localStorage.setItem("sda-directional-hrtf-v1", "true");
      enableObjectRenderingDefaults();
      playerRef.current?.setObjectRenderingEnabled(true);
      setDirectObjectHrtf(true);
    }
    setBinauralHead(next);
    setDenseBinauralObjects(nextManualDense);
    localStorage.setItem(BINAURAL_HEAD_STORAGE_KEY, next);
    localStorage.setItem(DENSE_BINAURAL_STORAGE_KEY, nextManualDense ? "1" : "0");
  };
  const applyPersonalHrtf = async (next: string, parameters?:PhrtfParameters, assessment?:unknown): Promise<string> => {
    if (personalHrtfBusy) throw new Error("HRTF 正在切换");
    setPersonalHrtfBusy(true);
    try {
      if(next==="generated"&&(parameters||assessment)){
        if(!window.sdaDesktop?.generatePersonalHrtf)throw new Error("生成与保存 pHRTF 需要新版桌面端");
        next=(await window.sdaDesktop.generatePersonalHrtf(parameters,assessment)).id;
      }
      await applyPersonalHrtfInternal(next);
      return next;
    }
    finally { setPersonalHrtfBusy(false); }
  };

  const [denseBinauralBusy, setDenseBinauralBusy] = useState(false);
  const changeKu100Calibration = async (next: boolean) => {
    if (binauralHead !== "ku100" || ku100CalibrationBusy || denseBinauralBusy) return;
    setKu100CalibrationBusy(true);
    const desktop = window.sdaDesktop;
    const previous = ku100Calibration;
    const effectiveDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, "ku100");
    let nativeChanged = false;
    try {
      const status = await desktop?.getNativeRendererStatus?.();
      if (status?.running) {
        if (!await desktop?.nativeRendererHrtf?.(nativeHrtfSetName("ku100",effectiveDense,next),0.04)) {
          throw new Error("原生渲染器未接受 KU100 校准切换");
        }
        nativeChanged = true;
      }
      await playerRef.current?.setBinauralHead(binauralHeadBaseUrl("ku100",next));
      await playerRef.current?.setDenseBinauralObjects(effectiveDense,denseBinauralBaseUrl(next));
      try { localStorage.setItem(KU100_CALIBRATION_KEY,next ? "1" : "0"); } catch {}
      setKu100Calibration(next);
    } catch (error) {
      try {
        if(nativeChanged) await desktop?.nativeRendererHrtf?.(nativeHrtfSetName("ku100",effectiveDense,previous),0.04);
        await playerRef.current?.setBinauralHead(binauralHeadBaseUrl("ku100",previous));
        await playerRef.current?.setDenseBinauralObjects(effectiveDense,denseBinauralBaseUrl(previous));
      } catch (restoreError) { setErrors(prev=>[...prev,`KU100 恢复失败: ${String(restoreError)}`]); }
      setErrors(prev=>[...prev,`KU100 校准切换失败: ${String(error)}`]);
    } finally { setKu100CalibrationBusy(false); }
  };
  const changeDenseBinauralObjects = useCallback(async (on: boolean) => {
    if (denseBinauralBusy) return;
    const allowed = !binauralHead.startsWith("personal-");
    const next = allowed && on;
    const previous = denseBinauralObjects;
    const effectiveNext = effectiveDenseBinauralObjects(currentCodecRef.current, next, binauralHead);
    const effectivePrevious = effectiveDenseBinauralObjects(currentCodecRef.current, previous, binauralHead);
    setDenseBinauralBusy(true);
    try {
      const desktop = window.sdaDesktop;
      const status = await desktop?.getNativeRendererStatus?.();
      if (status?.running && !await desktop?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead, effectiveNext, ku100Calibration), 0.04)) {
        throw new Error("原生渲染器未接受高解析 HRTF 设置");
      }
      await playerRef.current?.setDenseBinauralObjects(effectiveNext, denseBinauralBaseUrl(ku100Calibration,binauralHead));
      try { localStorage.setItem(DENSE_BINAURAL_STORAGE_KEY, next ? "1" : "0"); } catch {}
      setDenseBinauralObjects(next);
    } catch (error) {
      try {
        const desktop = window.sdaDesktop;
        if ((await desktop?.getNativeRendererStatus?.())?.running)
          await desktop?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,effectivePrevious,ku100Calibration),0.04);
        await playerRef.current?.setDenseBinauralObjects(effectivePrevious,denseBinauralBaseUrl(ku100Calibration,binauralHead));
      } catch (restoreError) { setErrors(prev=>[...prev,`HRTF 恢复失败: ${String(restoreError)}`]); }
      setErrors((prev) => [...prev, `高解析 HRTF 切换失败: ${String(error)}`]);
    } finally {
      setDenseBinauralBusy(false);
    }
  }, [binauralHead, denseBinauralBusy, denseBinauralObjects, ku100Calibration]);

  const resetBinauralEq = useCallback(() => {
    for (const band of ["low", "mid", "high"] as const) localStorage.setItem(`sda-binaural-eq-${band}-db`, "0");
    const next = { low: 0, mid: 0, high: 0 };
    setBinauralEqBands(next);
    playerRef.current?.setBinauralEqBands(next);
  }, []);

  const selectedHeadphoneProfile = headphoneProfiles.find((profile) => profile.id === headphoneProfileId) ?? null;
  const stereoProgram = track?.stereoSource === true || (track?.objectChannels === 0
    && track.bedLabels?.length === 2
    && new Set(track.bedLabels).size === 2
    && track.bedLabels.some((label) => label === "L" || label === "FrontLeft")
    && track.bedLabels.some((label) => label === "R" || label === "FrontRight"));
  const alacStereoProgram = stereoProgram && track?.codec === "alac";
  const alacUpmixActive = alacStereoProgram && alacStereoUpmixEnabled;
  useEffect(() => {
    if (!stereoProgram) setFloatPanel(current => current === "stereo" ? null : current);
  }, [stereoProgram]);

  const replay = useCallback(() => {
    const source = lastSourceRef.current;
    if (source) void play(source);
  }, [play]);

  useEffect(()=>{const api=window.sdaDesktop;if(!api?.bindAuthoredRoomEditor||!playerReady?.isEditableAuthoredMaster)return;return api.bindAuthoredRoomEditor((settings,profileId)=>playerReady.editAuthoredCinema(settings,profileId));},[playerReady]);

  const openFile = useCallback(async () => {
    const desktop = window.sdaDesktop;
    if (desktop?.browseMedia) { setMediaPicker("files"); return; }
    if (desktop?.pickFile) {
      const path = await desktop.pickFile();
      if (path) appendToPlaylist([{ kind: "path", path }]);
      return;
    }
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.accept = ".sdar,.mkv,.mka,.mp4,.m4a,.mp3,.wav,.bwf,.rf64,.bw64,.thd,.mlp,.ec3,.eac3,.ac3,.ac4,.av3a,.dts,.iamf,.mhas,.mha";
    input.onchange = () => appendToPlaylist([...input.files ?? []].map((file) => ({ kind: "file", file })));
    input.click();
  }, [appendToPlaylist]);

  const openFolder = useCallback(async () => {
    if (window.sdaDesktop?.browseMedia) { setMediaPicker("folder"); return; }
    const result = await window.sdaDesktop?.pickFolder?.();
    if (!result || result.canceled) return;
    appendToPlaylist(result.paths.map((path) => ({ kind: "path", path })));
  }, [appendToPlaylist]);

  const removePlaylistItem = useCallback((id: string) => {
    const current = playlistRef.current;
    const index = current.findIndex((item) => item.id === id);
    if (index < 0) return;
    const next = current.filter((item) => item.id !== id);
    const replacingCurrent = playlistCurrentIdRef.current === id;
    // Removing an upcoming/non-current item must still let the current item's
    // end callback choose the new next item. Only invalidate when its identity
    // is being replaced or removed.
    if (replacingCurrent) playlistRevisionRef.current++;
    playlistRef.current = next;
    setPlaylist(next);
    if (!replacingCurrent) return;
    const replacement = next[index] ?? next[index - 1] ?? null;
    playlistCurrentIdRef.current = replacement?.id ?? null;
    setPlaylistCurrentId(replacement?.id ?? null);
    if (replacement) playPlaylistItemRef.current(replacement.id);
    else {
      // Invalidate the active reader and dispose it; SdaPlayer intentionally has
      // no public stop because file/session disposal is the safe stop boundary.
      playRequestRef.current++;
      void window.sdaDesktop?.cancelStereoLoudness?.();
      void window.sdaDesktop?.closeAuthoredFile?.();
      const active = playerRef.current;
      const retiring = retiringPlayerRef.current;
      playerRef.current = null;
      retiringPlayerRef.current = null;
      setPlayerReady(null);
      void active?.dispose();
      if (retiring !== active) void retiring?.dispose();
      playingRef.current = false;
      pausedRef.current = false;
      setPlaying(false);
      setPaused(false);
    }
  }, []);

  const clearPlaylist = useCallback(() => {
    playlistRevisionRef.current++;
    playlistRef.current = [];
    playlistCurrentIdRef.current = null;
    setPlaylist([]);
    setPlaylistCurrentId(null);
    playRequestRef.current++;
    void window.sdaDesktop?.cancelStereoLoudness?.();
    const active = playerRef.current;
    const retiring = retiringPlayerRef.current;
    playerRef.current = null;
    retiringPlayerRef.current = null;
    setPlayerReady(null);
    void active?.dispose();
    if (retiring !== active) void retiring?.dispose();
    playingRef.current = false;
    pausedRef.current = false;
    setPlaying(false);
    setPaused(false);
  }, []);

  const authoredDiscreteLayout = track?.codec === "flac" && track.rawBedLabels && track.rawBedLabels.length > 2
    ? resolveAutoLayout(track.rawBedLabels, false, track.codec)
    : null;
  const stereoLayoutOnly = (stereoProgram && !alacUpmixActive) || (mode === "stereo" && !alacUpmixActive);
  const layoutOptions = authoredDiscreteLayout
    ? [{ value: "auto", label: `Dolby ${authoredDiscreteLayout}（源元数据）` }]
    : [
    ...(!stereoLayoutOnly ? [{value:"auto",label:`自动${detectedLayout ? `（${detectedLayout === "360RA-13" ? "360RA 13" : detectedLayout === "22.2" ? "22.2" : `Dolby ${detectedLayout}`}）` : ""}`}] : []),
    ...(Object.keys(LAYOUTS) as LayoutId[])
              .filter((id) => !track || (stereoLayoutOnly
                ? id === "2.0" || id === "2.1"
                : id !== "2.0" && id !== "2.1"))
              .filter((id) => id === "2.0" || id === "2.1" ||
                (["mpegh", "mha1", "mhm1"].includes(track?.codec ?? "")
                  ? id === "360RA-13" || id === "22.2"
                  : id !== "360RA-13" && id !== "22.2")).map(id=>({value:id,label:id === "11.1.8" ? (track?.codec === "iamf" ? "11.1.8（手动）" : "Dolby 11.1.8 · Atmos / 母版（手动）") : id === "22.2" ? "22.2 · 标准三层布局（手动）" : id === "360RA-13" ? "360RA · 13 音箱参考布局" : id === "2.1" ? "2.1（低音管理）" : id === "2.0" ? "2.0（立体声）" : `${track?.codec === "iamf" ? "IAMF" : "Dolby"} ${id}`})),
  ];

  const captureExportRenderState = async ():Promise<Record<string,unknown>> => {
    const snapshot = {
      schema:"sda.playback-snapshot",version:1,capturedAt:new Date().toISOString(),
      outputMode:mode,layout:{selection:layoutId,effective:layoutId==="auto"?detectedLayout??"7.1.4":layoutId,speakers:outputSpeakers},
      hrtf:{head:binauralHead,dense:denseBinauralObjects,calibrated:ku100Calibration,profile:sharedRenderProfile,directObjectHrtf},
      stereo:{renderMode:stereoRenderMode,upmix:alacStereoUpmixEnabled},
      balance:{volume:volumeBalanceEnabled,spatial:spatialBalanceEnabled},
      equalizer:{bands:binauralEqBands,lowFrequencyDiagnostic:binauralLowFrequencyDiagnostic,headphoneProfileId,profile:selectedHeadphoneProfile},
      nearField:readNearField(),sourceExtent:readSourceExtent(),
      monitoring:{volume,comparisonGainDb:comparisonGain.current,roomComparison,roomAudition},
      routing:{mutedSources:[...effectiveMutedIds],mutedSpeakers:[...effectiveSpeakerMutes],soloSpeakers:[...soloSpeakerNames],focusedSpeakers:[...focusedSpeakers],activeFocus:[...activeSpeakerFocus]},
      headTracking:{status:headTrackingStatus,pose:headTrackingSessionRef.current.latestPose,settings:{yawMode:"yaw",sensitivity:1,smoothingMs:220,deadZoneDegrees:2.5,maxDegreesPerSecond:480}},
      captureClock:{positionSeconds:position,durationSeconds:duration},
      source:{codec:track?.codec,sampleRate:track?.sampleRate,channels:track?.channels,rawBedLabels:track?.rawBedLabels},
    };
    const api=window.sdaDesktop;
    const [native,cinema,device]=await Promise.all([api?.getNativeRendererStatus?.(),api?.getCinemaSettings?.(),api?.getOutputDevices?.()]);
    if(!cinema||cinema.error)throw Error("读取当前房间参数失败："+(cinema?.error??"房间接口未就绪"));
    return JSON.parse(JSON.stringify({...snapshot,native,cinema,outputDevice:device?.status?{mode:device.status.mode,sampleRate:device.status.sampleRate,channels:device.status.channels,bufferMs:device.status.bufferMs,exclusive:device.status.requested.exclusive,remoteCompatible:device.status.requested.remoteCompatible,actualName:device.status.actualName}:null}));
  };

  const [remoteTools,setRemoteTools]=useState<RemoteTools|null>(null);
  const remoteToolsFetch=useRef<()=>Promise<void>>(async()=>{});
  const remoteRoomSettings=(settings:CinemaSettings)=>{const {monitor,...room}=settings;return room;};
  const remote = useRemoteSession({
    tools:remoteTools?{...remoteTools,head:binauralHead,dense:denseBinauralObjects,calibrated:ku100Calibration,layout:layoutId==="auto"?detectedLayout??"7.1.4":layoutId,
      locked:personalHrtfBusy||denseBinauralBusy||ku100CalibrationBusy||nativeRendererBusy||roomComparison!==null}:null,
    scene:{spherical:(["mpegh", "mha1", "mhm1"].includes(track?.codec ?? "")),objects,layout:outputSpeakers,muted:[...effectiveMutedIds],sounding:[...soundingObjectIds],hiddenSpeakers:[...effectiveSpeakerMutes],position,trackId:playlistCurrentId??""},
    balanceAnalysisProgress,
    layoutSelection:{value:layoutId,options:layoutOptions,locked:roomComparison!==null},
    source:track?{codec:track.codec,sampleRate:track.sampleRate,channels:track.rawBedLabels?.length??track.channels,objects:track.objectChannels}:undefined,
    artist:track?.artist, album:track?.album, coverUrl:track?.coverUrl, title:track?.title??fileNameRef.current??"",playing,paused,position,duration,volume,
    currentId:playlistCurrentId??"",playbackMode,stereoMode:stereoRenderMode,stereoAvailable:stereoProgram,volumeBalanceEnabled,appleLoudnessEnabled,
    playlist:playlist.map(item=>({id:item.id,title:item.title})),
  },async command=>{
    if(["play","next","previous","track","replay"].includes(command.action))await claimPlayback(command.controlOnly?"local":"remote");
    switch(command.action){
      case "play":
        if(paused){pausedRef.current=false;setPaused(false);await playerRef.current?.resume();}
        else if(!playing){
          if(lastSourceRef.current)replay();
          else if(playlistRef.current[0])playPlaylistItem(playlistRef.current[0].id);
          else throw Error("主机播放列表为空，请先在主机添加歌曲");
        }break;
      case "pause":pausedRef.current=true;setPaused(true);await playerRef.current?.pause();break;
      case "next":case "previous":{
        const items=playlistRef.current;if(!items.length)throw Error("主机播放列表为空");
        const next=adjacentPlaylistItemId(items,playlistCurrentIdRef.current,command.action==="next"?1:-1);
        if(next)await playPlaylistItem(next);break;
      }
      case "mediaPaths":appendToPlaylist((command.value as string[]).map(path=>({kind:"path",path})),command.controlOnly?"local":"remote");break;
      case "track":if(!playlistRef.current.some(item=>item.id===command.value))throw Error("歌曲已从主机列表移除");playPlaylistItem(String(command.value));break;
      case "replay":if(!lastSourceRef.current)throw Error("主机尚未选择歌曲");replay();break;
      case "volume":changeVolume(Number(command.value));break;
      case "playbackMode":changePlaybackMode(command.value as PlaybackMode);break;
      case "volumeBalance":changeVolumeBalance(command.value===true);break;
      case "appleLoudness":changeAppleLoudness(command.value===true);break;
      case "layout":
        if(roomComparison!==null)throw Error("请先退出对照试听");
        if(!layoutOptions.some(option=>option.value===command.value))throw Error("当前歌曲不支持此布局，请重新选择");
        changeLayout(command.value as LayoutId | "auto");break;
      case "stereoMode":await changeStereoRenderMode(command.value as StereoRenderMode);break;
      case "roomCancel":await window.sdaDesktop?.roomLabCancel?.();break;
      case "roomGenerate":{
        if(roomComparison!==null)throw Error("请先退出对照试听");
        const config=command.value as import("./vite-env").RoomSimulationConfig;
        if(config.layout!==(layoutId==="auto"?detectedLayout??"7.1.4":layoutId))throw Error("主机布局已经变化，请重新生成");
        if(!await window.sdaDesktop?.roomLabGenerate?.(config))throw Error("主机仿真接口不可用");
        await remoteToolsFetch.current();break;
      }
      case "roomApply":{
        const rooms=await window.sdaDesktop?.listCinemaRooms?.();
        const room=rooms?.find(r=>r.id===command.value);
        if(!room||room.layout!==(layoutId==="auto"?detectedLayout??"7.1.4":layoutId))throw Error("请选择与当前布局一致的房间");
        await applyRoomPreset(room.id);setAudioSettingsRevision(v=>v+1);await remoteToolsFetch.current();break;
      }
      case "roomDisable":await disableRoomPreset();setAudioSettingsRevision(v=>v+1);await remoteToolsFetch.current();break;
      case "roomSettings":case "monitorSettings":case "monitorAlign":case "monitorPreset":case "hardwarePreset":{
        if(roomComparison!==null)throw Error("主机正在对照试听，请先退出对照");
        const api=window.sdaDesktop,current=await api?.getCinemaSettings?.();
        if(!current)throw Error("主机音频设置不可用");
        const effectiveDense = effectiveDenseBinauralObjects(currentCodecRef.current, denseBinauralObjects, binauralHead);
        if(!playerRef.current&&!await api?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,effectiveDense,ku100Calibration),.04))throw Error("HRTF 未就绪");
        let next=current.settings,nextProfileId=current.profileId;
        const request=command.value as {expected:string;profileId?:string|null;settings:CinemaSettings & import("./vite-env").MonitorSettings};
        if(command.action==="roomSettings"){
          if(request.expected!==JSON.stringify({profileId:current.profileId,settings:remoteRoomSettings(current.settings)}))throw Error("房间已在主机更改，请撤销草稿并重新编辑");
          if(request.profileId!==undefined&&request.profileId!==current.profileId){
            const room=(await api?.listCinemaRooms?.())?.find(r=>r.id===request.profileId);
            if(!room||room.layout!==(layoutId==="auto"?detectedLayout??"7.1.4":layoutId))throw Error("请选择与当前布局一致的房间");
            nextProfileId=room.id;
          }
          next={...request.settings,monitor:current.settings.monitor};
        }else if(command.action==="monitorSettings"){
          if(request.expected!==JSON.stringify(current.settings.monitor))throw Error("监听已在主机更改，请撤销草稿并重新编辑");
          next={...next,monitor:request.settings};
        }else{
          const monitor=current.settings.monitor;if(!monitor)throw Error("监听设置不可用");
          if(command.action==="monitorPreset")next={...next,monitor:createMonitorPreset(String(command.value),monitor,outputSpeakers.map(s=>s.name))};
          if(command.action==="hardwarePreset")next={...next,monitor:createHardwarePreset(String(command.value),monitor)};
          if(command.action==="monitorAlign"){
            const room=(await api?.listCinemaRooms?.())?.find(r=>r.id===current.profileId);
            if(!room)throw Error("请先应用内置房间");
            next={...next,monitor:alignMonitorToRoom(room,current.settings,monitor,outputSpeakers.map(s=>s.name),layoutId==="auto"?detectedLayout??"7.1.4":layoutId)};
          }
        }
        if(!await api?.nativeRendererCinema?.(next,nextProfileId))throw Error("主机未接受音频设置");
        setAudioSettingsRevision(v=>v+1);await remoteToolsFetch.current();break;
      }
      case "hrtfRename":case "hrtfCopy":{
        const value=command.value as {id:string;name:string},api=window.sdaDesktop;
        if(command.action==="hrtfRename")await api?.renamePersonalHrtf?.(value.id,value.name);
        else await api?.personalHrtfArchive?.("copy",value.id,value.name);
        await remoteToolsFetch.current();break;
      }
      case "hrtfTune":{
        if(binauralHead.startsWith("personal-")||roomComparison!==null||personalHrtfBusy||denseBinauralBusy||ku100CalibrationBusy)throw Error("当前不能修改 HRTF 设置");
        const request=command.value as {dense:boolean;calibrated:boolean};
        const api=window.sdaDesktop;
        if(!await api?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,request.dense,request.calibrated),.04))throw Error("主机未接受 HRTF 设置");
        try{
          await playerRef.current?.setBinauralHead(binauralHeadBaseUrl(binauralHead,request.calibrated));
          await playerRef.current?.setDenseBinauralObjects(request.dense,denseBinauralBaseUrl(request.calibrated));
        }catch(e){await api?.nativeRendererHrtf?.(nativeHrtfSetName(binauralHead,denseBinauralObjects,ku100Calibration),.04);throw e;}
        setKu100Calibration(request.calibrated);setDenseBinauralObjects(request.dense);
        localStorage.setItem(KU100_CALIBRATION_KEY,request.calibrated?"1":"0");localStorage.setItem(DENSE_BINAURAL_STORAGE_KEY,request.dense?"1":"0");break;
      }
      case "hrtfGenerate":{
        if(playing&&!paused)throw Error("请先暂停歌曲，再保存测试结果");
        if(roomComparison!==null)throw Error("请先退出对照试听");
        const request=command.value as {parameters?:PhrtfParameters;assessment:unknown};
        await applyPersonalHrtf("generated",request.parameters,request.assessment);await remoteToolsFetch.current();break;
      }
      case "hrtf":
        if(roomComparison!==null)throw Error("主机正在对照试听，请先退出对照");
        await applyPersonalHrtf(String(command.value));await remoteToolsFetch.current();break;
      default:throw Error("不支持的远程操作");
    }
  },async replaceOutput=>{
    if(replaceOutput){
      // A receiver owns a different sidecar. Keep the playlist and source, but
      // retire the decoder whose native sources are about to disappear.
      playRequestRef.current++;
      void window.sdaDesktop?.cancelStereoLoudness?.();
      void window.sdaDesktop?.closeAuthoredFile?.();
          nativeSessionEpochRef.current++;
      const active=playerRef.current;const retiring=retiringPlayerRef.current;
      playerRef.current=null;retiringPlayerRef.current=null;setPlayerReady(null);
      playingRef.current=false;pausedRef.current=false;setPlaying(false);setPaused(false);
      await active?.dispose();if(retiring&&retiring!==active)await retiring.dispose();
    }else{pausedRef.current=true;setPaused(true);await playerRef.current?.pause();}
  },()=>({loading:playingRef.current&&!pausedRef.current&&(!playerRef.current?.hasStartedOutput()||nativeRemoteWaitingRef.current),
    position:playerRef.current?.positionSeconds()??0}));

  useEffect(()=>{
    if(remote.role!=="host")return;
    let alive=true,busy=false;
    const refresh=async()=>{
      if(busy)return;busy=true;
      try{
        const api=window.sdaDesktop;
        const [cinema,rooms,personal,generator]=await Promise.all([api?.getCinemaSettings?.(),api?.listCinemaRooms?.(),api?.listPersonalHrtf?.(),api?.roomLabStatus?.()]);
        if(alive&&cinema)setRemoteTools({cinema,generator,rooms:(rooms??[]).map(r=>({id:r.id,name:r.name,layout:r.layout,builtin:r.builtin})),
          heads:[...BINAURAL_HEADS.map(h=>({id:h.id,name:h.label})),...(personal??[]).map(h=>({id:h.id,name:h.name}))],
          speakers:outputSpeakers.map(s=>({name:s.name,label:speakerLabel(s.name),az:s.azimuth,el:s.elevation})),layout:"",head:"",locked:false});
      }catch(e){if(alive)setRemoteTools(v=>v?{...v,error:String(e)}:null);}finally{busy=false;}
    };
    remoteToolsFetch.current=refresh;void refresh();const timer=setInterval(()=>void refresh(),1500);
    return()=>{alive=false;clearInterval(timer);remoteToolsFetch.current=async()=>{};};
  },[remote.role,outputSpeakers]);

  if(remote.role==="client")return <RemoteClientView status={remote}/>;

  return (
    <div
      className={`app ${dragOver ? "drag" : ""}`}
      onDragOver={(e) => {
        e.preventDefault();
        setDragOver(true);
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={onDrop}
    >
      <WindowTitlebar />
      {errors.length > 0 && <div className="error-toast" onClick={() => setErrors([])}>{errors[errors.length - 1]}</div>}
      {mediaPicker && <MediaPicker mode={mediaPicker} onClose={() => setMediaPicker(null)} onSelect={paths => appendToPlaylist(paths.map(path => ({kind:"path",path})))}/>}
      <header>
        <h1><SdaLogo /><span>SDA<small>空间音频工作台</small></span></h1>
        <div className="controls">
          <Select
            value="binaural"
            disabled
            title={`桌面${isMac ? "CoreAudio" : "WASAPI"}原生渲染器当前仅提供固定虚拟扬声器的双耳 HRTF 输出`}
          >
            <option value="binaural">双耳 (耳机 HRTF)</option>
          </Select>
          <Select value={layoutId} disabled={roomComparison!==null} onChange={(e) => changeLayout(e.target.value as LayoutId | "auto")}>
            {layoutOptions.map(option=><option key={option.value} value={option.value}>{option.label}</option>)}
          </Select>
          <Select aria-label="实际佩戴耳机" title="默认通用耳机，无需适配型号；也可选择实际型号进行近似校准" value={headphoneSource} disabled={headphoneSwitchBusy} onChange={e=>{
            const source=e.target.value;
            if(headphoneProfileId)void changeHeadphoneCompensation(headphoneProfileId,source);
            else {setHeadphoneSource(source);localStorage.setItem("sda-headphone-simulation-source",source);}
          }}>
            <option value="reference">通用耳机（未校准）</option>
            {headphoneProfiles.map(p=><option key={p.id} value={p.id}>型号校准：{headphoneModelName(p.name)}</option>)}
          </Select>
          <Select
            aria-label="模拟目标耳机" value={headphoneProfileId ?? ""}
            disabled={mode !== "binaural"||headphoneSwitchBusy}
            title={mode === "binaural" ? "近似目标耳机的频响音色；未校准参考保留实际耳机自身音染" : "耳机模拟仅用于双耳输出"}
            onChange={(e) => void changeHeadphoneCompensation(e.target.value)}
          >
            <option value="">耳机模拟：关闭</option>
            {headphoneProfiles.map((profile) => (
              <option key={profile.id} value={profile.id}>模拟：{headphoneModelName(profile.name)}</option>
            ))}
          </Select>
          {window.sdaDesktop?.headphoneEditor && <button onClick={() => { setHeadphoneImportPath(null); setFloatPanel("headphone-editor"); }} title="制作、导入和导出 sdaheadphone，按 IP 在手机调试"><Headphones size={16} /><span>耳机适配</span></button>}
          {window.sdaDesktop?.importHeadphoneProfile && (
            <button disabled={profileBusy} onClick={() => void importHeadphoneProfile()} title="导入经 FIR、SHA-256、测量类别和来源证明验证的 profile.json">
              <Upload size={16} /><span>导入耳机档案</span>
            </button>
          )}
          <button
            onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
            title={theme === "dark" ? "切换到浅色模式" : "切换到深色模式"}
          >
            {theme === "dark" ? <Sun size={18} /> : <Moon size={18} />}
          </button>
          {window.sdaDesktop?.exportUpmixWav && <button title="导出音频" onClick={()=>setFloatPanel(v=>v==="export"?null:"export")}><FileAudio size={16}/><span>导出音频</span></button>}
          <button onClick={() => void openFile()}>
            <FolderOpen size={16} /><span>打开文件</span>
          </button>
          {window.sdaDesktop?.pickFolder && (
            <button onClick={() => void openFolder()}>
              <FolderPlus size={16} /><span>添加文件夹</span>
            </button>
          )}
          <button className="settings-toggle" onClick={() => setSettingsOpen((open) => !open)} title="系统设置" aria-expanded={settingsOpen}>
            <Settings size={18} />
          </button>
        </div>
      </header>

      {outputUnavailable && <button className="output-unavailable-notice" onClick={() => { setSettingsTab("output"); setSettingsOpen(true); }}>输出设备不可用 · 打开设置恢复</button>}
      {settingsOpen && (
        <div className="settings-layer" onMouseDown={() => setSettingsOpen(false)}>
          <section className="settings-panel" aria-label="系统设置" onMouseDown={(event) => event.stopPropagation()}>
            <div className="settings-header">
              <h2>系统设置</h2>
              <button className="settings-close" onClick={() => setSettingsOpen(false)} title="关闭系统设置" aria-label="关闭系统设置">
                <GlassRefraction strength={10}/><X size={20} />
              </button>
            </div>
            <div className="settings-tabs" role="tablist" aria-label="设置分类">
              {[
                { id: "output", label: "音频输出" },
                ...(window.sdaDesktop?.startNativeRenderer ? [{ id: "spatial", label: "空间音效" }] : []),
                { id: "eq", label: "耳机 EQ" },
                ...(window.sdaDesktop?.getHeadTrackingStatus ? [{ id: "tracking", label: "头部追踪" }] : []),
              ].map((tab) => (
                <button key={tab.id} id={`settings-tab-${tab.id}`} type="button" role="tab"
                  aria-selected={settingsTab === tab.id} aria-controls={`settings-content-${tab.id}`}
                  tabIndex={settingsTab === tab.id ? 0 : -1}
                  onKeyDown={(event) => {
                    const tabs = Array.from(event.currentTarget.parentElement!.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
                    const index = tabs.indexOf(event.currentTarget);
                    const next = event.key === "ArrowRight" ? (index + 1) % tabs.length : event.key === "ArrowLeft" ? (index - 1 + tabs.length) % tabs.length : event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1 : -1;
                    const target = tabs[next];
                    if (target) { event.preventDefault(); target.focus(); target.click(); }
                  }}
                  onClick={() => setSettingsTab(tab.id)}>{tab.label}</button>
              ))}
            </div>
            <div className="settings-content" id="settings-content-output" role="tabpanel" aria-labelledby="settings-tab-output" hidden={settingsTab !== "output"}>
            <OutputPanel />
            <fieldset className="settings-group">
              <legend>输出</legend>
              {track?.codec==="sdar"&&<p className="dim">当前按文件混音参数播放，已写入的音量与空间处理不会再次应用。</p>}
              <label className="settings-switch" title="按解码参考响度选择固定节目增益，统一作用于最终输出。启动参考确定后不会随段落自动降低音量；空间格式采用验证过的参考混音，保留对象和声道间的相对音量。峰值保护独立生效。">
                <span>音量平衡</span>
                <input
                  type="checkbox"
                  role="switch"
                  checked={track?.codec==="sdar"?false:volumeBalanceEnabled}
                  disabled={track?.codec==="sdar"}
                  onChange={(event) => changeVolumeBalance(event.target.checked)}
                />
              </label>
              <label className="settings-switch" style={{opacity:!volumeBalanceEnabled||track?.codec==="sdar"?0.45:1}} title="音量平衡开启时额外增加 1.5 dB，空间节目输出补偿由 +1.8 dB 调整为 +3.3 dB">
                <span>对齐 Apple 响度</span><input type="checkbox" role="switch" checked={volumeBalanceEnabled&&track?.codec!=="sdar"&&appleLoudnessEnabled} disabled={!volumeBalanceEnabled||track?.codec==="sdar"} onChange={event=>changeAppleLoudness(event.target.checked)}/>
              </label>
            </fieldset>
            {alacStereoProgram && <fieldset className="settings-group">
              <legend>ALAC 立体声</legend>
              <label className="settings-switch" title="由 SDA 已解码的 L/R PCM 生成伪 7.1.4 监听床层。它不会修改文件，也不是 Dolby Atmos 母版或可交付的 Atmos 文件。开启后自动布局显示 Dolby 7.1.4；关闭后恢复 2.0。">
                <span>上混为 7.1.4 <small>SDA 伪上混，使用 Dolby 布局，不改写源文件</small></span>
                <input type="checkbox" role="switch" checked={alacStereoUpmixEnabled}
                  onChange={(event) => changeAlacStereoUpmix(event.target.checked)} />
              </label>
            </fieldset>}
            <p className="dim">固定节目增益采用 −18 LUFS 监听参考；指定空间格式开启时使用 +1.8 dB 输出补偿，立体声及上混不叠加该补偿。峰值保护始终工作，上混另保留 −2 dB 校准。</p>
            </div>
            <div className="settings-content" id="settings-content-spatial" role="tabpanel" aria-labelledby="settings-tab-spatial" hidden={settingsTab !== "spatial"}>
            {window.sdaDesktop?.nativeRendererSpatialBalance && <fieldset className="settings-group" disabled={binauralHead !== "hrtfhq"||track?.codec==="sdar"}>
              <legend>SDA Spatial</legend>
              <label className="settings-switch" title="增强原有方向细节，不根据播放段落降低整个节目的音量。">
                <span>空间平衡</span>
                <input type="checkbox" role="switch" checked={track?.codec==="sdar"?false:spatialBalanceEnabled} onChange={(event) => void changeSpatialBalance(event.target.checked)} />
              </label>
            </fieldset>}
            <ListeningProfilePanel
              calibrationDisabled={binauralHead !== "hrtfhq" || track?.codec === "sdar"}
              diffuseFieldDisabled={track?.codec === "sdar"}
            />
            {window.sdaDesktop?.startNativeRenderer && (
              <fieldset className="settings-group settings-section">
                <legend>空间渲染</legend>
                <label className="settings-switch" title={`启动或停止桌面唯一的 Rust/${isMac ? "CoreAudio" : "WASAPI"} 空间输出。停止后桌面不会退回 Web Audio 输出。`}>
                  <span>音频输出 <small>{nativeRendererStatus?.running ? nativeRendererStatus.detail : "未启动（无法播放）"}</small></span>
                  <input type="checkbox" role="switch" checked={nativeRendererStatus?.running ?? false}
                    disabled={nativeRendererBusy} aria-label="音频输出" onChange={() => void toggleNativeRenderer()} />
                </label>
              </fieldset>
            )}
            {window.sdaDesktop?.startNativeRenderer&&<fieldset disabled={!directObjectHrtf} style={{border:0,padding:0,margin:0}}><SourceExtentPanel/><NearFieldPanel/></fieldset>}
            </div>
            <div className="settings-content" id="settings-content-eq" role="tabpanel" aria-labelledby="settings-tab-eq" hidden={settingsTab !== "eq"}>
            {mode !== "binaural" && <p className="settings-disabled">切换至双耳输出后可启用耳机 EQ。</p>}
            <fieldset className="settings-group settings-section" disabled={mode !== "binaural"}>
              <legend>耳机 EQ</legend>
              <p className="settings-description">最终双耳输出的三段连续调整，不改变空间渲染或耳机模拟档案。</p>
              <label className="settings-switch" title="将最终双耳低/中/高三段 EQ 全部恢复为 0 dB；不改变 HRTF、LFE 或耳机模拟档案。">
                <span>耳机 EQ 归零</span>
                <button type="button" onClick={resetBinauralEq}>归零</button>
              </label>
              <label className="settings-switch" title="仅用于鼓声 A/B：在最终双耳输出应用左右链接的 180 Hz、-3 dB low shelf。选择会在重启后恢复；不会改动 HRTF、LFE、主声道路由、物理多声道或耳机模拟 FIR。">
                <span>双耳低频诊断 <small>{binauralLowFrequencyDiagnostic === "low-cut" ? "180 Hz / -3 dB" : "参考（旁路）"}</small></span>
                <Select
                  value={binauralLowFrequencyDiagnostic}
                  onChange={(event) => changeBinauralLowFrequencyDiagnostic(event.target.value as "reference" | "low-cut")}
                >
                  <option value="reference">参考</option>
                  <option value="low-cut">低频诊断</option>
                </Select>
              </label>
              <div className="eq-console">
              {([
                ["low", "低频", "120 Hz"],
                ["mid", "中频", "1.2 kHz"],
                ["high", "高频", "6 kHz"],
              ] as const).map(([band, label, frequency]) => (
                <label className="eq-band-control" key={band}>
                  <span className="eq-band-label"><b>{label}</b><small>{frequency}</small></span>
                  <Slider
                    aria-label={`${label} EQ`}
                    aria-valuetext={`${binauralEqBands[band].toFixed(1)} dB`}
                    origin={0}
                    min="-12"
                    max="12"
                    step="0.5"
                    title="双击重置为 0.0 dB"
                    value={binauralEqBands[band]}
                    onChange={(event) => changeBinauralEqBand(band, Number(event.target.value))}
                    onDoubleClick={() => changeBinauralEqBand(band, 0)}
                  />
                  <output>{binauralEqBands[band] > 0 ? "+" : ""}{binauralEqBands[band].toFixed(1)} dB</output>
                  <span className="eq-scale" aria-hidden="true"><span>−12</span><span>0</span><span>+12 dB</span></span>
                </label>
              ))}
              </div>
            </fieldset>
            </div>
            <div className="settings-content" id="settings-content-tracking" role="tabpanel" aria-labelledby="settings-tab-tracking" hidden={settingsTab !== "tracking"}>
            {mode !== "binaural" && <p className="settings-disabled">切换至双耳输出后可启用头部追踪。</p>}
            {window.sdaDesktop?.getHeadTrackingStatus && (
              <fieldset className="settings-group settings-section" disabled={mode !== "binaural" || headTrackingBusy}>
                <legend>实验性 AirPods 头部追踪</legend>
                <p className="settings-description">
                  通过独立 helper 进程读取已配对 AirPods 的 motion data；不是 Apple Personalized Spatial Audio，不读取配对密钥。相对姿态流存在时变漂移，静止数秒后声像会缓慢回到最近一次重置的朝向（锚定回正）。
                </p>
                <p className="settings-description">
                  Helper：{headTrackingHelper?.usingBundled ? `内置 ${isMac ? "macOS" : "Windows"} helper` : headTrackingHelper?.configured ? `外部 ${headTrackingHelper.fileName}` : "未配置"}
                </p>
                <p className="settings-description">
                  状态：{headTrackingStatus?.running ? `运行中（${headTrackingStatus.source}；${headTrackingStatus.detail}）` : headTrackingStatus?.detail ?? "正在读取"}
                </p>
                <div className="settings-switch">
                  <span>Helper 来源</span>
                  <div>
                    <button onClick={() => void selectHeadTrackingHelper()} title={`选择其它${isMac ? "macOS" : "Windows"} AirPods 头追 helper${isMac ? "" : " (.exe)"}`}>选择外部</button>
                    {headTrackingHelper?.bundledAvailable && headTrackingHelper.externalSelected && (
                      <button onClick={() => void useBundledHeadTrackingHelper()} title="恢复使用 SDA 随附的 helper">使用内置</button>
                    )}
                  </div>
                </div>
                <div className="settings-switch">
                  <span>追踪控制</span>
                  <input type="checkbox" role="switch" aria-label="头部追踪" checked={headTrackingStatus?.running ?? false}
                    disabled={!headTrackingStatus?.running && !headTrackingHelper?.configured && !headTrackingHelper?.mockAvailable}
                    onChange={(event) => void setHeadTrackingRunning(event.target.checked)} />
                </div>
                <div className="settings-switch">
                  <span>面向前方</span>
                  <button
                    disabled={!headTrackingStatus?.running}
                    onClick={() => void recenterHeadTracking()}
                    title="将当前头部朝向设为前方"
                  >重置</button>
                </div>
                {headTrackingHelper?.mockAvailable && !headTrackingHelper.configured && (
                  <p className="settings-description">开发模式已启用模拟 yaw 追踪；它不访问 AirPods 或蓝牙硬件。</p>
                )}
                <p className="settings-description">请先在{isMac ? " macOS 蓝牙设置" : " Windows 设置"}中配对并连接 AirPods；关闭可能独占 motion stream 的其它 AirPods 控制程序。</p>
              </fieldset>
            )}
            </div>
          </section>
        </div>
      )}

      <main>
        <section className="view">
        {balanceAnalysisProgress !== null && <p role="status" className="settings-disabled" style={{position:"absolute",top:58,left:24,zIndex:4,pointerEvents:"none"}}>正在分析整曲响度 · {Math.round(balanceAnalysisProgress * 100)}%</p>}
{roomVisual&&!hrtfTestVisual?<Suspense fallback={<div className="flat-view">加载中</div>}><RoomRayView visual={roomVisual} onSelect={speaker=>setRoomVisual(v=>v?{...v,speaker}:null)}/></Suspense>:<LiveObjectView store={liveObjectView} showAllObjects={showAllObjects} spherical={(["mpegh", "mha1", "mhm1"].includes(track?.codec ?? ""))} showObjectNames={showObjectNames} testVisual={hrtfTestVisual} immersive={immersiveView} layout={outputSpeakers} theme={theme} mutedIds={effectiveMutedIds} focusedSpeakers={activeSpeakerFocus} onSpeakerFocus={speakerFocusLocked ? undefined : toggleSpeakerFocus} hiddenSpeakerNames={effectiveSpeakerMutes} />}
          <div className="scene-heading"><span>{(["mpegh", "mha1", "mhm1"].includes(track?.codec ?? "")) ? "360° 球形声场" : "空间声场"}</span><small>{layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId} <i /> <LiveObjectCount store={liveObjectView} showAllObjects={showAllObjects}/></small></div>
          <MiniPlayer
            track={track}
            position={position}
            duration={duration}
            playing={playing}
            paused={paused}
            objectCount={objects.length}
            volume={volume}
            canSkip={playlist.length>0}
            onPrevious={()=>{const id=adjacentPlaylistItemId(playlistRef.current,playlistCurrentIdRef.current,-1);if(id)void playPlaylistItem(id,"local").catch(error=>setErrors(prev=>[...prev,String(error)]));}}
            onNext={()=>{const id=adjacentPlaylistItemId(playlistRef.current,playlistCurrentIdRef.current,1);if(id)void playPlaylistItem(id,"local").catch(error=>setErrors(prev=>[...prev,String(error)]));}}
            onSeek={playerReady?.canSeek ? seconds => { setPosition(seconds); void playerRef.current?.seek(seconds).catch(error=>setErrors(prev=>[...prev,String(error)])); } : undefined}
            onTogglePlay={()=>void togglePlay().catch(error=>setErrors(prev=>[...prev,String(error)]))}
            playbackMode={playbackMode}
            onPlaybackModeChange={changePlaybackMode}
            playlistOpen={miniPlaylistOpen}
            onTogglePlaylist={() => {setMiniPlaylistOpen(open=>!open);setFloatPanel(current=>current==="playlist"?null:current);}}
            onShowMetadata={() => setFloatPanel("metadata")}
            onReplay={()=>void claimPlayback("local").then(replay).catch(error=>setErrors(prev=>[...prev,String(error)]))}
            onVolume={changeVolume}
          >
            <PlaylistPanel embedded playbackMode={playbackMode} onPlaybackModeChange={changePlaybackMode} items={playlist} currentId={playlistCurrentId} paused={paused} onPlay={id=>void playPlaylistItem(id,"local").catch(error=>setErrors(prev=>[...prev,String(error)]))} onRemove={removePlaylistItem} onClear={clearPlaylist} onClose={()=>setMiniPlaylistOpen(false)}/>
          </MiniPlayer>
        </section>
      </main>

      <div className="float-dock">
        {floatPanel==="roomcalibration"&&<CinemaPanel onClose={()=>setFloatPanel(null)} key={audioSettingsRevision} onBack={()=>setFloatPanel("roomlab")} layout={layoutId==="auto"?detectedLayout??"7.1.4":layoutId} speakers={outputSpeakers}/>}
        {floatPanel==="roomlab"&&<RoomLab onClose={()=>setFloatPanel(null)} key={audioSettingsRevision} onApply={applyRoomPreset} onDisable={disableRoomPreset} onCalibration={()=>setFloatPanel("roomcalibration")} layout={layoutId==="auto"?detectedLayout??"7.1.4":layoutId}
          snapshot={{layout:layoutId==="auto"?detectedLayout??"7.1.4":layoutId,muted:[...mutedSpeakerNames],solo:[...soloSpeakerNames],focus:[...focusedSpeakers]}}
          onRecall={recallLayoutMemory} onCompare={applyRoomComparison} onRestore={restoreRoomComparison} onVisual={setRoomVisual} comparison={roomComparison} visualSpeaker={roomVisual?.speaker} audition={roomAudition} onAudition={setRoomAudition}/>}
        {floatPanel === "head-tracking" && headTrackingStatus?.running && (
          <HeadTrackingTelemetryPanel renderedPose={headTrackingSessionRef.current.latestPose} onClose={()=>setFloatPanel(null)} samples={headTrackingTelemetry} />
        )}
        {floatPanel === "stream" && (
          <div className="panel float-panel desktop-sheet">
            <SheetHeading title="码流" onClose={()=>setFloatPanel(null)}/>
            {track ? (
              <dl>
                <dt>编码</dt>
                <dd>{track.codec==="sdar"?((track.objectChannels??0)>0?"SDAR Bed Channel With Objects":"SDAR Bed Channel"):track.codec}</dd>
                <dt>采样率</dt>
                <dd>{track.sampleRate} Hz</dd>
                <dt>原始声道</dt>
                <dd>{track.rawBedLabels?.length ? `${track.rawBedLabels.length} 声道 (${track.rawBedLabels.join(", ")})` : track.rawBedLabels ? "无声道床" : "等待首帧"}</dd>
                <dt>解码床层</dt>
                <dd>{track.bedLabels?.length ? `${track.bedLabels.length} 声道 (${track.bedLabels.join(", ")})` : track.bedLabels ? "无声道床" : "等待首帧"}</dd>
                <dt>对象 PCM</dt>
                <dd>{track.objectChannels === undefined ? "等待首帧" : `${track.objectChannels} 路动态对象`}</dd>
                <dt>渲染</dt>
                <dd>{mode === "multichannel"
                  ? `虚拟 ${layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId} → 耳机 L/R（native HRTF）`
                  : `虚拟 ${layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId} → 立体声 L/R`}</dd>
                <dt>容器</dt>
                <dd>{track.container}</dd>
                <dt>响度</dt>
                <dd>{programLoudness
                  ? `对白 ${programLoudness.dialogueLevelDb} LUFS → 目标 ${programLoudness.targetDb} LUFS（码流元数据，不参与立体声响度平衡）`
                  : "无响度元数据"}</dd>
                <dt>播放</dt>
                <dd>{position.toFixed(1)} s</dd>
                <dt>PCM 前瞻</dt>
                <dd>{health ? `已喂入 ${health.fedBufferedSeconds.toFixed(2)} s / 排队 ${health.queuedSeconds.toFixed(2)} s` : "等待数据"}</dd>
                <dt>双耳空间图</dt>
                <dd>{health
                  ? `${health.binaural.activeBankCount} 个活动 bank；空间卷积 ${health.binaural.totalSpatialConvolutions}（${health.binaural.banks.map((bank) => `${bank.bank}: ${bank.spatialConvolutions}${bank.directPaths ? `，直通 ${bank.directPaths}` : ""}`).join("；") || "未建图"}）`
                  : "等待图"}</dd>
                <dt>请求输出延迟</dt>
                <dd>{health
                  ? `请求 ${Math.round(health.requestedOutputLatencySeconds * 1000)} ms / 实际 base ${Math.round(health.baseLatencySeconds * 1000)} ms${health.outputLatencySeconds !== null ? ` / output ${Math.round(health.outputLatencySeconds * 1000)} ms` : ""} / ${health.audioContextSampleRate} Hz${health.outputLatencyHintLimited ? "（latency hint 未充分采纳）" : ""}；下次 ${Math.round(health.nextRecommendedOutputLatencySeconds * 1000)} ms`
                  : "等待数据"}</dd>
                <dt>解码实时倍率</dt>
                <dd>{health ? `${health.decodeRealtimeMultiplier.toFixed(2)}×（5 秒滑窗，前瞻填满后会被节流）` : "等待数据"}</dd>
                <dt>Worklet process</dt>
                <dd>{health ? `均值 ${health.tick.processMeanMs.toFixed(3)} ms / 最大 ${health.tick.processMaxMs.toFixed(3)} ms` : "等待 tick"}</dd>
                <dt>回调间隙</dt>
                <dd>{health
                  ? `累计 ${health.callbackGaps} 次；当前 ${health.tick.callbackGaps} 次（>25 ms ${health.tick.callbackGapsOver25Ms}）/ 最大 ${health.tick.callbackGapMaxMs.toFixed(1)} ms；2.5 秒 burst ${health.callbackGapWindowEvents} 次 / ${health.callbackGapWindowTicks} tick；5 秒持续 ${health.callbackGapDistributedEvents} 次 / ${health.callbackGapDistributedTicks} tick；升级 ${health.callbackGapEscalation}`
                  : "等待 tick"}</dd>
                <dt>断供样本</dt>
                <dd>{health
                  ? `累计 ${health.underrunSamples}；当前 ${health.tick.underrunSamples}（拒绝 ${health.tick.rejectedBatches} frame / ${health.tick.rejectedSources} source）`
                  : "等待 tick"}</dd>
                <dt>诊断</dt>
                <dd>{debug || "—"}</dd>
              </dl>
            ) : (
              <p className="dim">拖入 .mkv / .mp4 / .mp3 / .bwf / .wav / .thd / .ec3 / .ac4 / .av3a / .dts / .iamf / .mhas 文件开始</p>
            )}
          </div>
        )}
        {floatPanel === "metadata" && track && (
          <div className="panel float-panel desktop-sheet" aria-label="歌曲元数据">
            <SheetHeading title="歌曲元数据" onClose={()=>setFloatPanel(null)}/>
            <dl>
              <dt>文件名</dt>
              <dd>{fileNameRef.current ?? "—"}</dd>
              <dt>标题</dt>
              <dd>{track.title ?? "未写入"}</dd>
              <dt>艺人</dt>
              <dd>{track.artist ?? "未写入"}</dd>
              <dt>专辑</dt>
              <dd>{track.album ?? "未写入"}</dd>
              <dt>容器</dt>
              <dd>{track.container.toUpperCase()}</dd>
              <dt>编码</dt>
              <dd>{track.codec==="sdar"?((track.objectChannels??0)>0?"SDAR Bed Channel With Objects":"SDAR Bed Channel"):track.codec}</dd>
              <dt>采样率</dt>
              <dd>{track.sampleRate.toLocaleString()} Hz</dd>
              <dt>声道</dt>
              <dd>{track.channels} 声道</dd>
              <dt>文件时长</dt>
              <dd>{track.durationSec === undefined ? "未写入" : `${Math.floor(track.durationSec / 60)}:${String(Math.floor(track.durationSec % 60)).padStart(2, "0")}`}</dd>
            </dl>
          </div>
        )}
        {floatPanel === "binaural" && (
          <div className="panel float-panel desktop-sheet">
            <SheetHeading title="双耳元数据" onClose={()=>setFloatPanel(null)}/>
            <dl>
              <dt>来源</dt>
              <dd>{binauralMetadata?.available ? `BWF dbmd ${binauralMetadata.version ?? ""}` : "当前输入未携带可读取的 Binaural Render Mode"}</dd>
              <dt>模式表</dt>
              <dd>{binauralMetadata?.available ? `${binauralMetadata.modeTable.length} 个未绑定 ordinal（${binauralMetadata.modeTable.join(", ")}）` : "—"}</dd>
              <dt>元素映射</dt>
              <dd>{binauralMetadata?.available
                ? "公开 DBMD supplemental 解析结果未提供 ordinal 到 surround-bed 子声道或 3D object 的身份映射"
                : "—"}</dd>
              {binauralMetadata?.error && <><dt>状态</dt><dd>{binauralMetadata.error}</dd></>}
            </dl>
          </div>
        )}
        {floatPanel === "headphone-editor" && <HeadphoneProfileEditor importPath={headphoneImportPath} onClose={() => setFloatPanel(null)} />}
        {floatPanel === "headphone" && selectedHeadphoneProfile && (
          <div className="panel float-panel">
            <h2>耳机听感模拟</h2>
            <dl>
              <dt>模式</dt>
              <dd>{headphoneSource==="reference"?"通用耳机 → 目标音色":"实际耳机 → 目标耳机"}</dd>
              <dt>实际佩戴</dt><dd>{headphoneProfiles.find(p=>p.id===headphoneSource)?.name??"通用耳机（未校准，保留实际耳机自身音染）"}</dd>
              <dt>模拟目标</dt><dd>{selectedHeadphoneProfile.name}</dd>
              <dt>来源</dt>
              <dd>{selectedHeadphoneProfile.source}</dd>
              <dt>近似范围</dt><dd>基于公开校正曲线的频响音色转换；测量系统与目标曲线可能不同。不能复刻佩戴、失真或完整声场。</dd>
              <dt>电平</dt><dd>按粉红噪声参考能量匹配，保留最终峰值保护；实际歌曲的主观响度仍可能不同。</dd>
            </dl>
          </div>
        )}
        {floatPanel === "pinna" && (
          <div className="panel float-panel personal-hrtf-panel desktop-sheet">
            <SheetHeading title="耳廓" detail="个人档案与内置测量库" onClose={()=>setFloatPanel(null)}/>
            <PersonalHrtfPanel layout={outputSpeakers} currentHead={binauralHead} playing={playing&&!paused}
              onPrepare={async()=>{
                if(playingRef.current&&!pausedRef.current){
                  await playerRef.current?.pause();pausedRef.current=true;setPaused(true);
                }
                await claimPlayback("local");
              }}
              locked={personalHrtfBusy||denseBinauralBusy||ku100CalibrationBusy||nativeRendererBusy||roomComparison!==null}
              onApply={applyPersonalHrtf} onVisual={setHrtfTestVisual}/>
            <details className="phrtf-playback-library">
              <summary>内置测量库（仅用于歌曲播放）</summary>
            {binauralHead === "ku100" && <label className="settings-switch" title="关闭后使用原始 SADIE II 测量样本，保留原始电平、延时、左右差异和房间响应。影院、耳机 EQ 与输出音量仍独立生效。">
              <span>KU100 数据校准</span>
              <input type="checkbox" role="switch" aria-label="KU100 数据校准" checked={ku100Calibration}
                disabled={personalHrtfBusy||ku100CalibrationBusy||denseBinauralBusy||nativeRendererBusy||roomComparison!==null}
                onChange={event=>void changeKu100Calibration(event.target.checked)}/>
            </label>}
            <p className="settings-description">
              每个档案独立使用自己的空间响应。默认 SDA Spatial 与移动端采用同一套响应，其他测量档案可用于个人对照。播放中切换实时生效。
            </p>
            <div className="pinna-list">
              {BINAURAL_HEADS.map((head) => (
                <button
                  key={head.id}
                  className={`pinna-option ${binauralHead === head.id ? "active" : ""}`}
                  disabled={personalHrtfBusy || denseBinauralBusy || ku100CalibrationBusy || roomComparison!==null}
                  onClick={() => changeBinauralHead(head.id)}
                >
                  <b>{head.label}</b>
                  <small>{head.description}</small>
                  {binauralHead === head.id && <span className="pinna-current">使用中</span>}
                </button>
              ))}
            </div>
            <label className="settings-switch" title="使用当前档案的高解析方向集，SDA Spatial 为 542 个方向；关闭后可对照标准方向集。360RA 因含耳下层会在播放期间自动使用该网格；个人生成档案暂无独立高解析测量集。">
              <span>高解析 HRTF</span>
              <input
                type="checkbox"
                role="switch"
                disabled={personalHrtfBusy || binauralHead.startsWith("personal-") || denseBinauralBusy || ku100CalibrationBusy || nativeRendererBusy || roomComparison!==null}
                checked={denseBinauralObjects}
                onChange={(event) => changeDenseBinauralObjects(event.target.checked)}
              />
            </label>
            </details>
          </div>
        )}
        {floatPanel === "playlist" && !miniPlaylistOpen && <PlaylistPanel playbackMode={playbackMode} onPlaybackModeChange={changePlaybackMode} items={playlist} currentId={playlistCurrentId} paused={paused} onPlay={id=>void playPlaylistItem(id,"local").catch(error=>setErrors(prev=>[...prev,String(error)]))} onRemove={removePlaylistItem} onClear={clearPlaylist} onClose={()=>setFloatPanel(null)}/>}
        {floatPanel === "channels" && (
          <div className="panel obj-panel float-panel desktop-sheet" aria-label="输出音箱声道">
            <SheetHeading title="声道" detail={`${layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId} · ${outputSpeakers.length} 声道`} onClose={()=>setFloatPanel(null)}/>
            <div className="obj-head desktop-sheet-utility">
              {activeSpeakerFocus.size > 0 && <button className="obj-clear-solo" onClick={() => setFocusedSpeakers(new Set())}>取消聚焦 ×{activeSpeakerFocus.size}</button>}
              {soloSpeakerNames.size > 0 && <button className="obj-clear-solo" disabled={speakerMixLocked} onClick={() => toggleSpeakerSoloGroup([], true)}>取消独奏 ×{soloSpeakerNames.size}</button>}
            </div>
            <div className="speaker-group-tabs" role="group" aria-label="声道分组">
              {([ ["all", "全部"], ["top", "顶部"], ["front", "前方平面"], ["rear", "后方平面"] ] as const).map(([group, label]) => (
                <button key={group} aria-pressed={speakerGroup === group} onClick={() => setSpeakerGroup(group)}>{label}</button>
              ))}
            </div>
            {filteredSpeakers.some(speaker => speaker.name === "WideLeft") && <div className="speaker-pair-controls">
              <span className="obj-info"><strong>前宽声道 Lw / Rw</strong><small>9.1 新增 · 左右 60°</small></span>
              <span className="obj-ms">
                <button disabled={speakerMixLocked} className={`obj-ms-btn${WIDE_SPEAKERS.every(name => mutedSpeakerNames.has(name)) ? " m-on" : ""}`} aria-label="前宽声道 静音" aria-pressed={WIDE_SPEAKERS.every(name => mutedSpeakerNames.has(name))} title={speakerMixLocked ? "请先取消音箱聚焦" : "同时切换左前宽与右前宽静音"} onClick={() => toggleSpeakerMuteGroup(WIDE_SPEAKERS)}>M</button>
                <button disabled={speakerMixLocked} className={`obj-ms-btn${WIDE_SPEAKERS.every(name => soloSpeakerNames.has(name)) ? " s-on" : ""}`} aria-label="前宽声道 独奏" aria-pressed={WIDE_SPEAKERS.every(name => soloSpeakerNames.has(name))} title={speakerMixLocked ? "请先取消音箱聚焦" : "同时切换左前宽与右前宽独奏"} onClick={event => toggleSpeakerSoloGroup(WIDE_SPEAKERS, event.ctrlKey || event.metaKey)}>S</button>
              </span>
            </div>}
            <ul className="objects">
              {filteredSpeakers.length === 0 && <li className="speaker-group-empty">当前布局无此类声道</li>}
              {filteredSpeakers.map(speaker => {
                const label = speaker.name;
                const muted = mutedSpeakerNames.has(label);
                const soloed = soloSpeakerNames.has(label);
                const silenced = muted || (activeSpeakerSolo && !soloed);
                return <li key={label} className={`obj-row${soloed ? " obj-solo" : ""}${silenced ? " obj-muted" : ""}`}>
                  <span className="obj-info speaker-channel-label" title={label}><strong>{speakerLabel(label)}</strong><small>{speakerPosition(speaker)}</small></span>
                  <span className="obj-ms">
                    <button disabled={speakerMixLocked} className={`obj-ms-btn${muted ? " m-on" : ""}`} aria-label={`${label} 静音`} aria-pressed={muted} title={speakerMixLocked ? "请先取消音箱聚焦" : `${muted ? "取消静音" : "静音"} ${speakerLabel(label)}`} onClick={() => toggleSpeakerMuteGroup([label])}>M</button>
                    <button disabled={speakerMixLocked} className={`obj-ms-btn${soloed ? " s-on" : ""}`} aria-label={`${label} 独奏`} aria-pressed={soloed} title={speakerMixLocked ? "请先取消音箱聚焦" : "独奏此声道（Ctrl/Cmd+点击取消全部独奏）"} onClick={(event) => {
                      toggleSpeakerSoloGroup([label], event.ctrlKey || event.metaKey);
                    }}>S</button>
                  </span>
                </li>;
              })}
            </ul>
          </div>
        )}
        {floatPanel === "objects" && (
          <ObjectPanel showAllObjects={showAllObjects} onShowAllObjects={objects.length > 0 ? setShowAllObjects : undefined} showObjectNames={showObjectNames} onShowObjectNames={enabled=>{setShowObjectNames(enabled);try{localStorage.setItem("sda-object-names",String(enabled));}catch{}}} onClose={()=>setFloatPanel(null)}
            className="float-panel"
            objects={diagnosticObjects}
            mutedIds={mutedIds}
            soundingIds={soundingObjectIds}
            soloIds={soloIds}
            binauralMetadata={binauralMetadata}
            onToggleMute={toggleMute}
            onToggleSolo={toggleSolo}
          />
        )}
        {floatPanel === "export" && <UpmixExport source={lastSourceRef.current} codec={track?.codec??""} stereo={stereoProgram} volumeBalanceEnabled={volumeBalanceEnabled} spatialBalanceEnabled={spatialBalanceEnabled} captureRenderState={captureExportRenderState} onClose={()=>setFloatPanel(null)}/>}
        {stereoProgram && floatPanel === "stereo" && (
          <div className="panel float-panel" aria-label="立体声处理">
            <h2>立体声</h2>
            <div className="speaker-group-tabs" role="group" aria-label="立体声模式" style={{ gridTemplateColumns: "repeat(3, 1fr)" }}>
              {([["original", "原始立体声"], ["dry", "干声 HRTF"], ["room", "房间 HRTF"]] as const).map(([value, label]) => (
                <button key={value} aria-pressed={stereoRenderMode === value}
                  disabled={stereoRenderBusy || nativeRendererBusy}
                  onClick={() => void changeStereoRenderMode(value)}>{label}</button>
              ))}
            </div>
          </div>
        )}
        {floatPanel === "cinema" && <MonitorPanel onClose={()=>setFloatPanel(null)} key={`${roomComparison??"editing"}-${audioSettingsRevision}`} comparisonActive={roomComparison!==null} onExitComparison={restoreRoomComparison} layout={layoutId === "auto" ? detectedLayout ?? "7.1.4" : layoutId} speakers={outputSpeakers} />}
        {floatPanel === "remote" && <section className="panel float-panel desktop-sheet remote-sheet" aria-label="无线远程">
          <SheetHeading title="无线远程" onClose={()=>setFloatPanel(null)}/>
          <RemotePanel status={remote}/>
        </section>}
        <nav className="float-buttons" aria-label="音频工具">
          {window.sdaDesktop?.remoteSession && <button className={floatPanel==="remote"?"active":""} aria-expanded={floatPanel==="remote"} title="无线远程" onClick={()=>{setSettingsOpen(false);setFloatPanel(floatPanel==="remote"?null:"remote");}}><Wifi size={19}/><span>无线远程</span></button>}
          {window.sdaDesktop?.electron3D !== false && <button className={immersiveView ? "active" : ""} aria-pressed={immersiveView} title={immersiveView ? "退出沉浸视角" : "进入沉浸视角"} onClick={() => { setRoomVisual(null); setImmersiveView(value => !value); }}><ScanFace size={19} /><span>沉浸</span></button>}
          {roomVisual&&floatPanel!=="roomlab"&&<button onClick={()=>setRoomVisual(null)}><RotateCcw size={19} /><span>返回声场</span></button>}
          <button className={floatPanel==="roomlab"?"active":""} onClick={()=>setFloatPanel(floatPanel==="roomlab"?null:"roomlab")} title="房间实验室"><Box size={19} /><span>房间</span></button>
          <button className={floatPanel === "cinema" ? "active" : ""} title="监听处理器" aria-expanded={floatPanel === "cinema"}
            onClick={() => setFloatPanel(floatPanel === "cinema" ? null : "cinema")}><SlidersHorizontal size={19} /><span>监听</span></button>
          {stereoProgram && <button
            className={floatPanel === "stereo" ? "active" : ""}
            title="立体声处理" aria-expanded={floatPanel === "stereo"}
            onClick={() => setFloatPanel(floatPanel === "stereo" ? null : "stereo")}
          ><AudioLines size={19} /><span>立体声</span></button>}
          {headTrackingStatus?.running && (
            <button
              className={`head-tracking-toggle ${floatPanel === "head-tracking" ? "active" : ""}`}
              title="查看头部追踪实时数据"
              aria-label="查看头部追踪实时数据"
              aria-expanded={floatPanel === "head-tracking"}
              onClick={() => setFloatPanel(floatPanel === "head-tracking" ? null : "head-tracking")}
            ><ScanFace size={19} /><span>头追</span></button>
          )}
          <button
            className={floatPanel === "stream" ? "active" : ""}
            title="码流信息"
            onClick={() => setFloatPanel(floatPanel === "stream" ? null : "stream")}
          ><FileAudio size={19} /><span>码流</span></button>
          <button
            className={floatPanel === "binaural" ? "active" : ""}
            title="双耳元数据"
            onClick={() => setFloatPanel(floatPanel === "binaural" ? null : "binaural")}
          ><Headphones size={19} /><span>双耳</span></button>
          {selectedHeadphoneProfile && (
            <button
              className={floatPanel === "headphone" ? "active" : ""}
              title="耳机模拟详情"
              onClick={() => setFloatPanel(floatPanel === "headphone" ? null : "headphone")}
            ><Headphones size={19} /><span>耳机</span></button>
          )}
          <button
            className={floatPanel === "playlist" ? "active" : ""}
            title={`播放列表 (${playlist.length})`}
            onClick={() => setFloatPanel(floatPanel === "playlist" ? null : "playlist")}
          ><ListMusic size={19} /><span>列表</span></button>
          <button
            className={floatPanel === "objects" ? "active" : ""}
            title={`对象 (${diagnosticObjects.length})`}
            onClick={() => setFloatPanel(floatPanel === "objects" ? null : "objects")}
          ><Orbit size={19} /><span>对象</span></button>
          <button
            className={floatPanel === "channels" ? "active" : ""}
            title="声道静音与独奏"
            aria-expanded={floatPanel === "channels"}
            onClick={() => setFloatPanel(floatPanel === "channels" ? null : "channels")}
          ><Speaker size={19} /><span>声道</span></button>
          {mode === "binaural" && (
            <button
              className={floatPanel === "pinna" ? "active" : ""}
              title="选择人头麦/耳廓（HRTF）"
              onClick={() => setFloatPanel(floatPanel === "pinna" ? null : "pinna")}
            ><Ear size={19} /><span>耳廓</span></button>
          )}
        </nav>
      </div>
    </div>
  );
}
