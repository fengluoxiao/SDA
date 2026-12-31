import { importHeadphoneAsset, isHeadphoneFile, openHeadphoneLink } from "./src/headphone-profiles";
import { listeningProfile, nativeListeningProfile, DEFAULT_LISTENING_PROFILE, withDiffuseFieldTuning, withPerSourceDiffuseField, type ListeningProfile } from "./src/listening-profile";
import { cleanupRetiredAiSettings } from "./src/retired-ai-cleanup";
import { readExternalLyric, releaseLyricPickerCopy, readFileLyrics } from "./src/lyric-files";
import { lyricSources, type LyricSource } from "./src/mobile-lyrics";
import { FileOpenLyrics, lyricTrackMetadata, type LyricPreparationOptions } from "./src/file-open-lyrics";
import { primeArtworkColor } from "./src/artwork-color";
import { hasSystemVolumeSlider } from "./src/SystemVolumeSlider";
import React from "react";
import { Platform, Alert, Linking, AppState, type NativeEventSubscription } from "react-native";
import renderingPresets from "./rendering-presets.json";
import { prepare360RaMp4, type MpeghMp4Host } from "./src/mpeghMp4";
import { nextPlaylistItemId, adjacentPlaylistItemId, type PlaybackMode } from "../web/src/playbackOrder";
import * as DocumentPicker from "expo-document-picker";
import { RemotePlayer, type TrackMetadata, type QueueTrack } from "./src/RemotePlayer";
import { type MobileObjectPoint } from "./src/MobileObjectScene";

interface PlaybackStatus {
  soundingObjectIds?: number[];
  authoredPlayback?:boolean;
  binauralEnabled?: boolean; objectRendering?: boolean; listenerYawDegrees?: number;
  outputLayout: "2.0" | "7.1.4" | "360RA-13";
  sourceCodec: string;
  alacUpmixActive: boolean;
  outputChannels: number;
  systemSpatial360RAActive: boolean;
  consumedSamplePos: number;
  decodedSamplePos: number;
  positionMs: number;
  fifoFrames: number;
  pendingBatches: number;
  paused: boolean;
  hrtfReady: boolean;
  hrtfDirections: number;
  directObjectHrtf: boolean;
  directionalHrtf: boolean;
  objectConvolverCount: number;
  continuousObjectCount: number;
  nearFieldEnabled: boolean;
  roomEnabled: boolean;
}
interface IOSPlaybackSnapshot {
  generation: number; trackHash: string; hasPlayback: boolean;
  feedDone: boolean; feedError: string | null; durationMs: number;
  status: Partial<PlaybackStatus> & { preparingAudio?: boolean };
  objects: Record<string, ObjectPoint>; hrtfStatus: string;
}
interface ObjectPoint extends MobileObjectPoint { samplePos: number; hasPos: boolean }
interface SdaEngineModule extends MpeghMp4Host {
  addListener?(name: "onMediaCommand", callback: (event: { command: string; hash: string; paused?: boolean }) => void): NativeEventSubscription;
  addListener?(name: "onHeadphoneImport", callback: () => void): NativeEventSubscription;
  takeHeadphoneImportResult?(): string;
  configurePlaybackQueue?(json: string, mode: string): void;
  currentTrackHash?(): string;
  playbackSnapshot?(includeObjects: boolean): string;
  contentHash(uri: string): Promise<string>;
  preparePlayback?(displayName: string): Promise<void>;
  prepareStereoTrack?(uri: string, displayName: string, contentHash: string): Promise<boolean>;
  retainQueueTrack?(uri: string, displayName: string, contentHash: string): Promise<string>;
  discardUnqueuedTrack?(uri: string): Promise<void>;
  playbackQueueSnapshot?(): string;
  skipPlayback?(direction: number): boolean;
  discardPickerCopy?(uri: string): Promise<boolean>;
  metadata(uri: string): Promise<string>;
  durationMs(uri: string): Promise<number>;
  playUri(uri: string, displayName: string, headYawDegrees: number, contentHash: string, programmeLoudnessLufs?: number | null): Promise<string>;
  seekTo?(positionMs: number, contentHash: string): Promise<boolean>;
  pause(): boolean;
  resume(): boolean;
  stop(): boolean;
  status(): string;
  objects(): string;
  setHeadYaw(degrees: number): void;
  resetHeadPose(): void;
  setHeadTracking?(enabled: boolean): void;
  setBinauralEnabled?(enabled: boolean): void;
  headTrackingStatus?(): string;
  feedError(): string | null;
  feedDone(): boolean;
  setVolume(volume: number): void;
  setVolumeBalance(enabled: boolean): void;
  setAppleLoudness?(enabled: boolean): void;
  setJocSparsePredictorRestart?(enabled: boolean): void;
  setSpatialEnhancement?(enabled: boolean): void;
  setListeningProfile?(json: string): Promise<string> | void;
  setDiffuseFieldTuning?(enabled: boolean): Promise<string>;
  setPerSourceDiffuseField?(enabled: boolean): Promise<string>;
  hrtfStatus(): string;
  renderingSettings(): string;
  set360RaSystemSpatialAudio?(enabled: boolean): boolean;
  setAlacStereoUpmix?(enabled: boolean): boolean;
  setStereoSystemSpatialAudio?(enabled: boolean): boolean;
  setNowPlayingMetadata?(contentHash: string, metadataJson: string): void;
  setObjectRendering(direct: boolean, directional: boolean): void;
  setRenderingPreset(id: string): Promise<void>;
  setSpatialCueDb?(db: number): Promise<void>;
  rooms(): string;
  setRoom(id: string): Promise<void>;
  setNearField(enabled: boolean, metresPerUnit: number): Promise<void>;
}
interface State {
  listeningProfile: ListeningProfile;
  authoredPlayback:boolean;
  binauralEnabled: boolean;
  headTrackingEnabled: boolean;
  headTrackingStatus: string;
  alacStereoUpmix: boolean; systemSpatialStereo: boolean;
  sourceCodec: string; alacUpmixActive: boolean; outputChannels: number;
  spatialCueDb: number;
  spatialCueBusy: boolean;
  systemSpatial360RA: boolean;
  systemSpatial360RAActive: boolean;
  layout: "2.0" | "7.1.4" | "360RA-13";
  playbackMode: PlaybackMode;
  queue: QueueTrack[];
  queueIndex: number;
  busy: boolean;
  importing: boolean;
  preparingAudio: boolean;
  playbackPageRequest: number;
  playing: boolean;
  ended: boolean;
  paused: boolean;
  selectedUri: string;
  fileName: string;
  positionMs: number;
  decodedMs: number;
  durationMs: number;
  metadata: TrackMetadata;
  fifoFrames: number;
  objects: ObjectPoint[];
  soundingObjectIds?: number[];
  hrtfStatus: string;
  headYaw: number;
  error: string | null;
  hrtfSet: "standard" | "dense" | "dense-raw";
  hrtfWetWeight: number;
  directObjects: boolean;
  directionalObjects: boolean;
  renderingStatus: string;
  volume: number;
  volumeBalanceEnabled: boolean;
  appleLoudnessEnabled: boolean;
  jocSparsePredictorRestart: boolean;
  spatialEnhancementEnabled: boolean;
  rooms: { id: string; name: string; layout: string }[];
  roomId: string;
  roomBusy: boolean;
  nearField: boolean;
  metresPerUnit: number;
  nearFieldBusy: boolean;
}

export default class App extends React.Component<Record<string, never>, State> {
  state: State = {
    authoredPlayback:false,
    binauralEnabled: true,
    headTrackingEnabled: false, headTrackingStatus: "未启用",
    alacStereoUpmix: false, systemSpatialStereo: false, sourceCodec: "", alacUpmixActive: false, outputChannels: 2,
    listeningProfile: { ...DEFAULT_LISTENING_PROFILE },
    spatialCueDb: -6, spatialCueBusy: false,
    systemSpatial360RA: false, systemSpatial360RAActive: false,
    layout: "7.1.4",
    playbackMode: "sequence",
    queue: [],
    queueIndex: -1,
    volume: 1,
    volumeBalanceEnabled: false,
    appleLoudnessEnabled: false,
    jocSparsePredictorRestart: false,
    spatialEnhancementEnabled: false,
    rooms: [], roomId: "", roomBusy: false,
    nearField: false, metresPerUnit: 1, nearFieldBusy: false,
    busy: false,
    importing: false,
    preparingAudio: false,
    playbackPageRequest: 0,
    playing: false,
    ended: false,
    paused: false,
    selectedUri: "",
    fileName: "",
    positionMs: 0,
    decodedMs: 0,
    durationMs: 0,
    metadata: {},
    fifoFrames: 0,
    objects: [], soundingObjectIds: undefined,
    hrtfStatus: "KU100 尚未加载",
    headYaw: 0,
    error: null,
    hrtfSet: "dense",
    hrtfWetWeight: 0,
    directObjects: true,
    directionalObjects: true,
    renderingStatus: "KU100 · 等待播放",
  };
  private lifecycleSubscriptions: NativeEventSubscription[] = [];
  private engine?: SdaEngineModule;
  private artworkPreview = false;
  private previewTicker?: ReturnType<typeof setInterval>;
  private changingTrack = false;
  private importingFiles = false;
  private lastIOSPlaybackGeneration = -1;
  private poller?: ReturnType<typeof setInterval>;

  private foreground = AppState.currentState !== "background" && AppState.currentState !== "inactive";

  private restartStatusPolling() {
    if (this.poller) clearInterval(this.poller);
    // Native audio feeds independently of JS. Background JS only handles
    // end/error while runnable; never poll objects or rebuild hidden UI.
    this.poller = setInterval(() => this.pollStatus(), this.foreground ? (Platform.OS === "ios" ? 125 : 80) : (Platform.OS === "ios" ? 1000 : 250));
  }

  componentDidMount() {
    void cleanupRetiredAiSettings();
    if (__DEV__ && !(globalThis as any).expo?.modules?.SdaEngine &&
        require("expo-constants").default.executionEnvironment === "storeClient") {
      this.artworkPreview = true;
      this.setState(require("./dev-preview/fixture").createArtworkPreview());
      let previous = Date.now();
      this.previewTicker = setInterval(() => {
        const now = Date.now(), elapsed = Math.max(0, Math.min(500, now - previous)); previous = now;
        if (this.state.playing && !this.state.paused && !this.state.ended) this.setState(state => {
          const positionMs = Math.min(state.durationMs, state.positionMs + elapsed);
          return { positionMs, ended: positionMs >= state.durationMs, paused: positionMs >= state.durationMs };
        });
      }, 100);
      return;
    }
    const showPlayback = () => this.setState(previous => ({ playbackPageRequest: previous.playbackPageRequest + 1 }));
    this.lifecycleSubscriptions.push(Linking.addEventListener("url", ({ url }) => {
      if (/^(sda|app\.sda\.mobile):\/\/now-playing(?:[/?#]|$)/.test(url)) showPlayback();
      else if (Platform.OS !== "android") { void openHeadphoneLink(url); }
    }));
    if (Platform.OS !== "android") void Linking.getInitialURL().then(uri => { if (uri) void openHeadphoneLink(uri); });
    this.lifecycleSubscriptions.push(AppState.addEventListener("change", state => {
      this.foreground = state === "active";
      if (this.foreground) void cleanupRetiredAiSettings();
      if (this.poller) this.restartStatusPolling();
      if (state === "active" && (this.state.playing || this.state.ended)) { showPlayback(); this.pollStatus(); }
    }));
    // UI-only simulator fixture: never start a decoder/audio session. The
    // native smokeStage export returns an empty string in ordinary launches.
    if ((globalThis as any).expo?.modules?.SdaGlassButton?.smokeStage?.() === "mini-player") {
      this.setState({ selectedUri: "ci://mini-player", fileName: "Mini-player", metadata: { title: "正在播放的歌曲", artist: "SDA UI smoke" } });
    }
    try {
      const engine = this.getEngine();
      this.attachLiveNativeQueue(engine);
      if (Platform.OS === "android" && engine.addListener) {
        const consumeHeadphoneImport = () => {
          const message = engine.takeHeadphoneImportResult?.();
          if (!message) return;
          try { const result = typeof message === "string" ? JSON.parse(message) : message;
            Alert.alert(result.ok ? "耳机配置已导入" : "耳机配置导入失败", result.ok ? `${result.name}\n请在设置中为当前输出设备绑定配置。` : result.error);
          } catch {}
        };
        this.lifecycleSubscriptions.push(engine.addListener("onHeadphoneImport", consumeHeadphoneImport));
        consumeHeadphoneImport();
        this.lifecycleSubscriptions.push(engine.addListener("onMediaCommand", event => {
          if (event.hash !== this.state.queue[this.state.queueIndex]?.contentHash) return;
          if (event.command === "next") this.skipTrack(1);
          else if (event.command === "previous") this.skipTrack(-1);
          else if (event.command === "state") this.setState({ paused: event.paused === true });
          else if (event.command === "stop") this.setState({ playing: false, paused: false, ended: false, positionMs: 0, objects: [], soundingObjectIds: undefined });
        }));
      }
      const settings = JSON.parse(engine.renderingSettings());
      const loadedListeningProfile = listeningProfile(settings.listeningProfile);
      this.appliedListeningProfile = loadedListeningProfile;
      this.setState({ hrtfSet: settings.hrtfSet === "standard" ? "standard" : settings.hrtfSet === "dense-raw" ? "dense-raw" : "dense",
        binauralEnabled: settings.binauralEnabled !== false,
        headTrackingEnabled: settings.binauralEnabled !== false && settings.headTrackingEnabled === true,
        alacStereoUpmix: settings.alacStereoUpmix === true, systemSpatialStereo: settings.systemSpatialStereo === true,
        listeningProfile: loadedListeningProfile,
        spatialCueDb: settings.spatialCueDb ?? -6,
        hrtfWetWeight: settings.hrtfWetWeight ?? 0, directObjects: settings.direct, directionalObjects: settings.directional,
        volumeBalanceEnabled: settings.volumeBalanceEnabled === true,
        appleLoudnessEnabled: settings.appleLoudnessEnabled === true,
        jocSparsePredictorRestart: settings.jocSparsePredictorRestart === true,
        spatialEnhancementEnabled: settings.spatialEnhancementEnabled === true,
        systemSpatial360RA: Platform.OS === "ios" && settings.systemSpatial360RA === true,
        roomId: settings.roomId || "", rooms: JSON.parse(this.getEngine().rooms()),
        nearField: settings.nearField === true, metresPerUnit: settings.metresPerUnit ?? 1 });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  }

  private setBinauralEnabled = (enabled: boolean) => {
    try {
      const engine = this.getEngine();
      if (!engine.setBinauralEnabled) throw new Error("请更新原生模块以切换空间音频");
      engine.setBinauralEnabled(enabled);
      this.setState(previous => ({ binauralEnabled: enabled, headTrackingEnabled: enabled && previous.headTrackingEnabled, headYaw: enabled ? previous.headYaw : 0, error: null }));
    } catch (error) { this.setState({ error: error instanceof Error ? error.message : String(error) }); }
  };

  private setHeadTracking = (enabled: boolean) => {
    if (Platform.OS !== "ios") return;
    try {
      const engine = this.getEngine();
      if (!engine.setHeadTracking) throw new Error("请更新 iOS 原生模块以启用头部追踪");
      if (enabled && !this.state.binauralEnabled) { engine.setBinauralEnabled?.(true); this.setState({ binauralEnabled: true }); }
      engine.setHeadTracking(enabled);
      this.setState({ headTrackingEnabled: enabled, headYaw: 0,
        headTrackingStatus: engine.headTrackingStatus?.() ?? "", error: null });
    } catch (error) { this.setState({ error: error instanceof Error ? error.message : String(error) }); }
  };

  private setSystemSpatial360RA = (enabled: boolean) => {
    if (Platform.OS !== "ios") return false;
    try {
      const setter = this.getEngine().set360RaSystemSpatialAudio;
      if (!setter) throw new Error("当前 iOS 原生模块不支持系统空间音频开关");
      if (setter(enabled) === false) return false;
      this.setState({ systemSpatial360RA: enabled, error: null });
      return true;
    } catch (error) {
      this.setState({error: error instanceof Error ? error.message : String(error)});
      return false;
    }
  };

  private setAlacStereoUpmix = (enabled: boolean) => {
    try {
      const setter = this.getEngine().setAlacStereoUpmix;
      if (!setter) throw new Error("请更新原生模块以启用 ALAC 上混");
      if (setter(enabled) === false) return false;
      this.setState({ alacStereoUpmix: enabled, error: null });
      return true;
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
      return false;
    }
  };
  private setSystemSpatialStereo = (enabled: boolean) => {
    if (Platform.OS !== "ios") return false;
    try {
      const setter = this.getEngine().setStereoSystemSpatialAudio;
      if (!setter) throw new Error("请更新 iOS 原生模块以启用立体声系统空间音频");
      if (setter(enabled) === false) return false;
      this.setState({ systemSpatialStereo: enabled, error: null });
      return true;
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
      return false;
    }
  };

  private cueUpdatePending = false;
  private listeningProfileRevision = 0;
  private appliedListeningProfileRevision = 0;
  private appliedListeningProfile: ListeningProfile | null = null;
  private listeningProfilePending = 0;
  private recordListeningProfile(revision: number, profile: ListeningProfile) {
    if (revision > this.appliedListeningProfileRevision) {
      this.appliedListeningProfileRevision = revision;
      this.appliedListeningProfile = profile;
    }
    if (revision === this.listeningProfileRevision) this.setState({ listeningProfile: profile, error: null });
  }
  private async applyListeningProfile(
    request: () => string | void | Promise<string | void>,
    fallback?: ListeningProfile,
  ) {
    const revision = ++this.listeningProfileRevision;
    this.listeningProfilePending += 1;
    try {
      const result = await request();
      const profile = typeof result === "string" ? nativeListeningProfile(result) : fallback;
      if (!profile) throw new Error("原生返回了无效的试听参数");
      this.recordListeningProfile(revision, profile);
    } catch (error) {
      if (revision === this.listeningProfileRevision) {
        this.setState({
          listeningProfile: this.appliedListeningProfile ?? this.state.listeningProfile,
          error: null,
        });
      }
      throw error;
    } finally {
      this.listeningProfilePending -= 1;
    }
  }
  private setSpatialCueDb = async (db: number) => {
    if(this.state.authoredPlayback)return;
    if (this.changingTrack || this.state.busy || this.cueUpdatePending || ![0, -3, -6, -9, -12].includes(db)) return;
    this.cueUpdatePending = true;
    this.setState({ spatialCueBusy: true, error: null });
    try {
      const engine = this.getEngine();
      if (!engine.setSpatialCueDb) throw new Error("请更新原生模块以调整空间线索");
      await engine.setSpatialCueDb(db);
      this.setState({ spatialCueDb: db });
    } catch (error) { this.setState({ error: error instanceof Error ? error.message : String(error) }); }
    finally { this.cueUpdatePending = false; this.setState({ spatialCueBusy: false }); }
  };

  private setRenderingPreset = async (id: string) => {
    if(this.state.authoredPlayback)return;
    if (this.changingTrack || this.state.busy || this.state.roomBusy || this.state.nearFieldBusy) return;
    if (!renderingPresets.some(profile => profile.id === id)) return;
    this.changingTrack = true;
    this.setState({ busy: true, error: null });
    try {
      const engine = this.getEngine();
      // Replace only the live DSP graph; never stop/reopen or reset playback.
      await engine.setRenderingPreset(id);
      const settings = JSON.parse(engine.renderingSettings());
      this.setState({ hrtfSet: settings.hrtfSet === "standard" ? "standard" : settings.hrtfSet === "dense-raw" ? "dense-raw" : "dense",
        hrtfWetWeight: settings.hrtfWetWeight ?? 0,
        directObjects: settings.direct, directionalObjects: settings.directional,
        nearField: settings.nearField, roomId: settings.roomId,
        hrtfStatus: engine.hrtfStatus() });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    } finally {
      this.changingTrack = false;
      this.setState({ busy: false });
    }
  };

  private setObjectRendering = (direct: boolean, directional: boolean) => {
    if(this.state.authoredPlayback)return;
    try {
      this.getEngine().setObjectRendering(direct, directional);
      this.setState({ directObjects: direct, directionalObjects: directional, error: null });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private setRoom = async (roomId: string) => {
    if(this.state.authoredPlayback)return;
    if (this.state.roomBusy) return;
    this.setState({ roomBusy: true, error: null });
    try {
      await this.getEngine().setRoom(roomId);
      this.setState({ roomId });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    } finally { this.setState({ roomBusy: false }); }
  };

  private setNearField = async (nearField: boolean, metresPerUnit: number) => {
    if(this.state.authoredPlayback)return;
    if (this.state.nearFieldBusy) return;
    this.setState({ nearFieldBusy: true, error: null });
    try {
      await this.getEngine().setNearField(nearField, metresPerUnit);
      this.setState({ nearField, metresPerUnit });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    } finally { this.setState({ nearFieldBusy: false }); }
  };

  componentWillUnmount() {
    this.fileOpenLyrics?.dispose(); this.fileOpenLyrics = undefined;
    if (this.previewTicker) clearInterval(this.previewTicker);
    for (const subscription of this.lifecycleSubscriptions) subscription.remove();
    this.lifecycleSubscriptions = [];
    if (this.poller) clearInterval(this.poller);
  }

  private attachLyrics = (uri: string, source: LyricSource) => {
    this.setState(state => {
      const append = (metadata: TrackMetadata): TrackMetadata => ({ ...metadata, lyrics: [source, ...lyricSources(metadata.lyrics).filter(s => s.source !== "external")] });
      return { queue: state.queue.map(track => track.uri === uri ? { ...track, metadata: append(track.metadata) } : track),
        metadata: state.selectedUri === uri ? append(state.metadata) : state.metadata };
    }, () => { if (!this.artworkPreview) { try { this.syncNativeQueue(); } catch { /* Lyrics must not interrupt a playing source. */ } } });
  };

  private getEngine(): SdaEngineModule {
    const module = (globalThis as any).expo?.modules?.SdaEngine;
    if (!module) throw new Error("SdaEngine native module is not registered");
    this.engine = module as SdaEngineModule;
    return this.engine;
  }

  private fileOpenLyrics?: FileOpenLyrics;
  private lyricPreparationOptions: LyricPreparationOptions = { ready: false, onlineEnabled: false };
  private onLyricPreparationPreferences = (options: LyricPreparationOptions) => { this.lyricPreparationOptions = options; };
  private getFileOpenLyrics() {
    if (!this.fileOpenLyrics) {
      this.fileOpenLyrics = new FileOpenLyrics(); this.fileOpenLyrics.configure(this.lyricPreparationOptions);
      this.fileOpenLyrics.select(this.state.queue[this.state.queueIndex]?.contentHash || this.state.selectedUri);
    }
    return this.fileOpenLyrics;
  }

  private chooseFile = async () => {
    if (this.importingFiles || this.changingTrack || this.state.busy) return;
    const lyricPreparation = this.getFileOpenLyrics();
    this.importingFiles = true;
    this.setState({ importing: true, error: null });
    try {
      const result = await DocumentPicker.getDocumentAsync({
        type: "*/*",
        copyToCacheDirectory: true,
        multiple: true,
      });
      if (result.canceled) return;
      const headphoneAssets = result.assets.filter(asset => isHeadphoneFile(asset.name));
      for (const asset of headphoneAssets) await importHeadphoneAsset(asset);
      if (headphoneAssets.length) Alert.alert("耳机配置已导入", "请在设置中为当前输出设备选择并绑定配置。");
      if (headphoneAssets.length === result.assets.length) return;
      const audioAssets = result.assets.filter(asset => !/\.(?:lrc|ttml|sdaheadphone)$/i.test(asset.name));
      const sidecars = result.assets.filter(asset => /\.(?:lrc|ttml)$/i.test(asset.name));
      const lyricAttachments = new Map<string, LyricSource>();
      const stem = (name: string) => name.replace(/\.[^.]+$/, "").normalize("NFC").toLocaleLowerCase();
      for (const asset of sidecars) {
        try {
          const source = await readExternalLyric(asset.uri, asset.name, asset.size);
          const match = audioAssets.find(audio => stem(audio.name) === stem(asset.name));
          if (match) lyricAttachments.set(match.uri, source);
          else if (audioAssets.length === 1) lyricAttachments.set(audioAssets[0]!.uri, source);
          else if (!audioAssets.length && this.state.selectedUri) this.attachLyrics(this.state.selectedUri, source);
          else throw Error("请先选择歌曲，或同时选择同名歌曲与歌词文件");
        } finally { await releaseLyricPickerCopy(asset.uri); }
      }
      if (!audioAssets.length) return;
      const knownHashes = new Set(this.state.queue.filter(track => !track.preparation).map(track => track.contentHash));
      let lyricsTargetChosen = false;
      const batch = Date.now();
      const pending: QueueTrack[] = audioAssets.map((asset, i) => ({
        contentHash: `pending:${batch}:${i}`, uri: asset.uri, name: asset.name, metadata: {},
        preparation: { state: "loading", progress: 0, stage: "等待处理" },
      }));
      await new Promise<void>(resolve => this.setState(state => ({ queue: [...state.queue, ...pending] }), resolve));
      let importError: string | null = null;
      for (const [assetIndex, asset] of audioAssets.entries()) {
        const pendingId = pending[assetIndex]!.contentHash;
        const lyricsToken = Symbol(pendingId);
        let importHash = "";
        let retainedUri: string | undefined;
        let importCancelled = false, lyricsTarget = false;
        const patch = (update: Partial<QueueTrack>) => this.setState(state => ({
          queue: state.queue.map(track => (track.contentHash === pendingId || (importHash && track.contentHash === importHash && !track.preparation)) ? { ...track, ...update } : track),
        }));
        const progress = (value: number, stage: string) => patch({ preparation: { state: "loading", progress: value, stage } });
        try {
        const extension = asset.name.split(".").pop()?.toLowerCase();
        if (!extension || !["wav", "sdar", "eac3", "ec3", "ac4", "m4a", "mp4", "mp3", "mhas", "av3a"].includes(extension)) {
          throw new Error("请选择 SDA WAV 母版、.sdar、SDA M4A、.eac3/.ec3、.ac4、.av3a、.mp3、.mhas，或包含立体声 ALAC、Atmos/360RA/Audio Vivid 音轨的 .m4a/.mp4 文件");
        }
        progress(.02, "校验文件");
        // Header/tag reads run before and alongside the long hash/audio work.
        // Settle both jobs explicitly so an early metadata failure cannot leave
        // an unhandled hash rejection (or vice versa).
        const metadataTask = Promise.resolve().then(() => this.getEngine().metadata(asset.uri))
          .then(value => JSON.parse(value) as TrackMetadata)
          .then(value => ({ ok: true as const, value }), error => ({ ok: false as const, error }));
        const hashTask = Promise.resolve().then(() => this.getEngine().contentHash(asset.uri))
          .then(value => ({ ok: true as const, value }), error => ({ ok: false as const, error }));
        const embeddedTask = readFileLyrics(asset.uri, () => importCancelled).catch(() => []);
        const header = await metadataTask; if (!header.ok) throw header.error;
        const metadata = header.value;
        const attached = lyricAttachments.get(asset.uri);
        const sourcesTask = embeddedTask.then(embedded => [...(attached ? [attached] : []), ...lyricSources(metadata.lyrics), ...embedded]);
        if (!lyricsTargetChosen) {
          lyricsTarget = lyricsTargetChosen = true;
          lyricPreparation.open(lyricsToken, lyricTrackMetadata(metadata), sourcesTask);
        }
        const hashed = await hashTask; if (!hashed.ok) throw hashed.error;
        const contentHash = hashed.value;
        importHash = contentHash;
        if (knownHashes.has(contentHash)) {
          importCancelled = true;
          if (lyricsTarget) { lyricPreparation.discard(lyricsToken); lyricsTargetChosen = false; }
          this.setState(state => {
            const selected = state.queue[state.queueIndex]?.contentHash;
            const queue = state.queue.filter(track => track.contentHash !== pendingId);
            return { queue, queueIndex: selected ? queue.findIndex(track => track.contentHash === selected) : -1 };
          });
          await this.getEngine().discardPickerCopy?.(asset.uri).catch(() => {});
          continue;
        }
        if (lyricsTarget) lyricPreparation.bind(lyricsToken, contentHash);
        progress(.08, "读取歌曲信息");
        // Read only metadata ranges while the original container is still available.
        // Demuxing 360RA can later replace this URI with its raw compressed track.
        const sources = await sourcesTask;
        if (sources.length) metadata.lyrics = sources;
        if (metadata.coverUri) void primeArtworkColor(metadata.coverUri, metadata.artworkColor).catch(() => {});
        patch({ metadata });
        const track: QueueTrack = { contentHash, uri: asset.uri, name: asset.name, metadata };
        // Both platforms finish compressed-track preparation before displaying ready.
        const prepared = await this.prepareTrack(track, p => progress(.12 + p.fraction * .86, p.stage));
        if (Platform.OS === "android") {
          progress(.985, "准备音频引擎");
          await this.getEngine().preparePlayback?.(prepared?.name ?? track.name);
        }
        if (prepared) {
          track.uri = prepared.uri;
          track.metadata = { ...track.metadata, durationMs: prepared.durationMs || track.metadata.durationMs,
            programmeLoudnessLufs: prepared.programmeLoudnessLufs };
        }
        if (lyricsTarget) lyricPreparation.bind(lyricsToken, contentHash, lyricTrackMetadata(track.metadata));
        if (this.getEngine().retainQueueTrack) {
          const playbackName = prepared?.name ?? track.name;
          const retained = await this.getEngine().retainQueueTrack?.(track.uri, playbackName, contentHash);
          if (retained) { retainedUri = retained; track.uri = retained; if (prepared) prepared.uri = retained; }
          track.playbackName = playbackName;
        }
        progress(.99, "完成准备");
        await new Promise<void>((resolve, reject) => this.setState(state => {
          const selected = state.queue[state.queueIndex]?.contentHash;
          const queue = state.queue.filter(item => item.contentHash === pendingId || item.contentHash !== contentHash || !item.preparation)
            .map(item => item.contentHash === pendingId ? track : item);
          if (state.queueIndex < 0) return { queue, queueIndex: queue.findIndex(item => item.contentHash === contentHash),
            selectedUri: track.uri, fileName: track.name, metadata: track.metadata, durationMs: track.metadata.durationMs ?? 0 };
          return { queue, queueIndex: selected ? queue.findIndex(item => item.contentHash === selected) : state.queueIndex, selectedUri: state.selectedUri, fileName: state.fileName,
            metadata: state.metadata, durationMs: state.durationMs };
        }, () => { try { this.syncNativeQueue(); resolve(); } catch (error) { reject(error); } }));
        knownHashes.add(contentHash);
        // Ownership transfers only after queue persistence succeeds. The original picker
        // copy and demux session are now redundant; the library file remains untouched.
        if (retainedUri) {
          await this.getEngine().discardPickerCopy?.(asset.uri).catch(() => {});
          await prepared?.release?.().catch(() => {});
          this.preparedTracks.delete(contentHash);
        }
        } catch (error) {
          importCancelled = true;
          if (lyricsTarget) { lyricPreparation.discard(lyricsToken); lyricsTargetChosen = false; }
          importError = error instanceof Error ? error.message : String(error);
          patch({ contentHash: importHash || pendingId, preparation: { state: "failed", progress: 0, stage: "准备失败", error: importError } });
          const failedHash = importHash;
          const failed = this.preparedTracks.get(failedHash);
          await failed?.release?.().catch(() => {});
          this.preparedTracks.delete(failedHash);
          await this.getEngine().discardPickerCopy?.(asset.uri).catch(() => {});
          if (retainedUri) await this.getEngine().discardUnqueuedTrack?.(retainedUri).catch(() => {});
        }
      }
      if (importError) this.setState({ error: importError });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    } finally {
      this.importingFiles = false;
      this.setState({ importing: false });
    }
  };

  private attachLiveNativeQueue = (engine: SdaEngineModule) => {
    if (!engine.playbackQueueSnapshot || this.state.queue.length) return;
    const saved = JSON.parse(engine.playbackQueueSnapshot()) as { queue: { hash: string; uri: string; name: string; originalName?: string; metadata: TrackMetadata }[]; currentHash: string; mode: PlaybackMode };
    if (!saved.queue?.length) return;
    const playback = engine.playbackSnapshot ? JSON.parse(engine.playbackSnapshot(false)) as IOSPlaybackSnapshot : null;
    if (!playback?.hasPlayback) return; // Cold launches never restore a previous playlist.
    const queue: QueueTrack[] = saved.queue.map(row => ({ contentHash: row.hash, uri: row.uri,
      name: row.originalName || row.name, playbackName: row.name, metadata: row.metadata ?? {} }));
    const queueIndex = Math.max(0, queue.findIndex(row => row.contentHash === saved.currentHash));
    const track = queue[queueIndex]!;
    this.setState({ queue, queueIndex, playbackMode: saved.mode, selectedUri: track.uri, fileName: track.name,
      metadata: track.metadata, durationMs: track.metadata.durationMs ?? 0, playing: playback?.hasPlayback === true,
      ended: playback?.feedDone === true }, () => { if (playback?.hasPlayback || playback?.feedDone) { this.restartStatusPolling(); this.pollStatus(); } });
  };

  // Preparation owns temporary tracks until both platforms retain one session-owned playback copy.
  private preparedTracks = new Map<string, Awaited<ReturnType<typeof prepare360RaMp4>>>();
  private prepareTrack = async (track: QueueTrack, onProgress?: (p: import("./src/mpeghMp4").ImportProgress) => void) => {
    if(track.metadata.authoredPlayback || track.playbackName)return null;
    if (!this.preparedTracks.has(track.contentHash)) {
      this.preparedTracks.set(track.contentHash, await prepare360RaMp4(this.getEngine(), track.uri, track.name, onProgress));
    }
    return this.preparedTracks.get(track.contentHash) ?? null;
  };
  private syncNativeQueue = () => {
    this.engine?.configurePlaybackQueue?.(JSON.stringify(this.state.queue.filter(track => !track.preparation).map(track => {
      const prepared = this.preparedTracks.get(track.contentHash);
      return { hash: track.contentHash, uri: prepared?.uri ?? track.uri, name: prepared?.name ?? track.playbackName ?? track.name, originalName: track.name,
        metadata: { ...track.metadata, durationMs: prepared?.durationMs || track.metadata.durationMs } };
    })), this.state.playbackMode);
  };
  private setPlaybackMode = (playbackMode: PlaybackMode) => this.setState({ playbackMode }, this.syncNativeQueue);

  private skipTrack = (direction: 1 | -1) => {
    if (this.engine?.skipPlayback && this.state.playing) { this.engine.skipPlayback(direction); return; }
    const items = this.state.queue.filter(track => !track.preparation).map(track => ({ id: track.contentHash }));
    const currentId = this.state.queue[this.state.queueIndex]?.contentHash ?? null;
    const nextId = adjacentPlaylistItemId(items, currentId, direction);
    if (nextId !== null) void this.selectTrack(this.state.queue.findIndex(track => track.contentHash === nextId));
  };

  private seekSerial = 0;
  private seekTo = async (positionMs: number) => {
    if (this.state.busy || this.changingTrack || !this.state.selectedUri || !Number.isFinite(positionMs) || this.state.durationMs <= 0) return;
    const serial = ++this.seekSerial;
    const source = this.state.selectedUri;
    try {
      if (!this.state.playing && !this.state.paused && !this.state.ended) {
        await this.selectTrack(this.state.queueIndex);
        if (this.state.error || source !== this.state.selectedUri || serial !== this.seekSerial) return;
      }
      const engine = this.getEngine();
      if (!engine.seekTo) throw new Error("当前运行环境没有原生定位模块");
      const target = Math.max(0, Math.min(positionMs, Math.max(0, this.state.durationMs - 1)));
      const track = this.state.queue[this.state.queueIndex];
      if (!track || track.preparation) return;
      await engine.seekTo(target, track.contentHash);
      if (serial !== this.seekSerial || source !== this.state.selectedUri) return;
      // The native output clock publishes the new position. Do not fake a UI jump
      // or reopen/reanalyse the song while the current renderer is seeking.
      this.setState(state => ({ error: null, ended: false, playing: state.ended ? true : state.playing,
        paused: state.ended ? false : state.paused }));
      this.restartStatusPolling();
    } catch (error) {
      if (serial === this.seekSerial && source === this.state.selectedUri) this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private playSelected = () => this.selectTrack(this.state.queueIndex);

  private selectTrack = async (index: number) => {
    const track = this.state.queue[index];
    if (this.changingTrack || this.state.busy || !track || track.preparation) return;
    this.changingTrack = true;
    this.setState({ queueIndex: index, selectedUri: track.uri, fileName: track.name, metadata: track.metadata,
      durationMs: track.metadata.durationMs ?? 0, busy: true, preparingAudio: false, playing: false, error: null, ended: false, paused: false, positionMs: 0, decodedMs: 0, fifoFrames: 0, objects: [], soundingObjectIds: undefined,
      authoredPlayback:false,sourceCodec: "", alacUpmixActive: false, systemSpatial360RAActive: false, outputChannels: 2 });
    try {
      const engine = this.getEngine();
      if (!this.poller) this.restartStatusPolling();
      this.setState({ hrtfStatus: engine.hrtfStatus() });
      const imported = await this.prepareTrack(track);
      if (imported?.programmeLoudnessLufs !== undefined) {
        track.metadata = { ...track.metadata, programmeLoudnessLufs: imported.programmeLoudnessLufs };
      }
      this.syncNativeQueue();
      // playUri owns stop/start atomically; do not stop audio before asynchronous preparation.
      await engine.playUri(imported?.uri ?? track.uri, imported?.name ?? track.playbackName ?? track.name, this.state.headYaw, track.contentHash,
        imported?.programmeLoudnessLufs ?? track.metadata.programmeLoudnessLufs ?? null);
      engine.setNowPlayingMetadata?.(track.contentHash, JSON.stringify({ ...track.metadata, durationMs: imported?.durationMs || track.metadata.durationMs }));
      if (imported?.durationMs) this.setState({ durationMs: imported.durationMs });
      const settings = JSON.parse(engine.renderingSettings());
      this.setState({ volumeBalanceEnabled: settings.volumeBalanceEnabled === true,
        appleLoudnessEnabled: settings.appleLoudnessEnabled === true,
        jocSparsePredictorRestart: settings.jocSparsePredictorRestart === true,
          roomId: settings.roomId || "", layout: settings.layout, systemSpatial360RAActive: settings.systemSpatial360RAActive === true });
      // Retain the queue-owned compressed track for repeat/next. Interruptions use resume, never reimport.
      engine.setVolume(hasSystemVolumeSlider ? 1 : this.state.volume);
      const nativePaused = Platform.OS === "android" && JSON.parse(engine.status()).paused === true;
      this.setState({ playing: true, ended: false, paused: nativePaused, error: null });
    } catch (error) {
      this.setState({ playing: false, error: error instanceof Error ? error.message : String(error) });
    } finally {
      this.changingTrack = false;
      this.setState({ busy: false });
    }
  };

  private pollStatus() {
    try {
    if (Platform.OS === "ios" && this.listeningProfilePending > 0) return;
    if (Platform.OS === "ios" && this.foreground && !this.state.busy && !this.changingTrack) {
      const detail = this.engine?.headTrackingStatus?.();
      if (detail !== undefined && detail !== this.state.headTrackingStatus) this.setState({ headTrackingStatus: detail });
    }

      const engine = this.engine;
      if (!engine || (!this.state.playing && !(engine.playbackSnapshot && this.state.ended)) || this.state.busy || this.changingTrack) return;
      if (engine.playbackSnapshot) {
        this.pollIOSPlayback(engine);
        return;
      }
      const feedError = engine.feedError();
      const feedDone = engine.feedDone();
      if (!this.foreground) {
        if (feedDone || feedError) this.setState({ playing: !feedDone, ended: feedDone, error: feedError ?? this.state.error }, () => {
          if (feedDone && !feedError) this.advancePlaylist();
        });
        return;
      }
      const hash = engine.currentTrackHash?.();
      const index = this.state.queue.findIndex(track => track.contentHash === hash);
      if (index >= 0 && index !== this.state.queueIndex) {
        const track = this.state.queue[index]!;
        const prepared = this.preparedTracks.get(track.contentHash);
        this.setState({ queueIndex: index, selectedUri: track.uri, fileName: track.name, metadata: track.metadata,
          durationMs: prepared?.durationMs || track.metadata.durationMs || 0 });
      }
      const value = JSON.parse(engine.status()) as Partial<PlaybackStatus>;
      const objects = JSON.parse(engine.objects()) as Record<string, ObjectPoint>;
      this.setState({
        preparingAudio: (value as Partial<PlaybackStatus> & { preparingAudio?: boolean }).preparingAudio === true,
        positionMs: value.positionMs ?? 0,
        headYaw: this.state.headTrackingEnabled && Number.isFinite(value.listenerYawDegrees) ? value.listenerYawDegrees! : this.state.headYaw,
        decodedMs: ((value.decodedSamplePos ?? 0) * 1000) / 48000,
        fifoFrames: value.fifoFrames ?? 0,
        authoredPlayback:value.authoredPlayback===true,sourceCodec: value.sourceCodec ?? "", alacUpmixActive: value.alacUpmixActive === true, outputChannels: value.outputChannels ?? 2,
        systemSpatial360RAActive: value.systemSpatial360RAActive === true,
        layout: value.outputLayout ?? this.state.layout,
        soundingObjectIds: feedDone ? [] : value.soundingObjectIds,
        objects: feedDone ? [] : Object.values(objects).filter((object) => object.hasPos && object.pos.every(Number.isFinite)),
        paused: value.paused ?? this.state.paused,
        playing: feedDone ? false : this.state.playing,
        ended: feedDone,
        error: feedError ?? this.state.error,
        hrtfStatus: engine.hrtfStatus(),
        renderingStatus: this.playbackDescription(value, feedDone),
      }, () => {
        if (feedDone && !feedError) {
          this.advancePlaylist();
        }
      });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  }

  private playbackDescription(value: Partial<PlaybackStatus>, feedDone: boolean): string {
    if(value.authoredPlayback)return `SDA Renderer · ${value.outputLayout??"7.1.4"} · 文件混音参数${value.roomEnabled?" · 房间仿真":""}`;
    return value.systemSpatial360RAActive ? `${value.sourceCodec === "alac" ? `ALAC 立体声 → ${value.alacUpmixActive ? "7.1.4 上混" : "2.0"}` : value.sourceCodec === "av3a" ? "Audio Vivid → 7.1.4" : "360RA → 7.1.4"} · 苹果系统输出 · KU100 已旁路` : value.binauralEnabled === false ? "直接下混 · HRTF 已关闭" : value.objectRendering === false ? "床声道兼容 · HRTF" : feedDone ? "KU100 · 等待播放" : !value.hrtfReady ? "KU100 · 等待引擎加载"
          : `KU100${value.hrtfDirections === 128 ? " 高解析" : ""} · ${value.hrtfDirections} 方向 · ${value.directionalHrtf ? "实际方向" : value.directObjectHrtf || value.nearFieldEnabled ? "逐对象" : "虚拟扬声器"} · 纯直达 · ${value.objectConvolverCount ?? 0} 个独立卷积`;
  }

  private pollIOSPlayback(engine: SdaEngineModule) {
    const snapshot = JSON.parse(engine.playbackSnapshot!(this.foreground)) as IOSPlaybackSnapshot;
    if (!Number.isSafeInteger(snapshot.generation) || snapshot.generation < this.lastIOSPlaybackGeneration) return;
    const changed = snapshot.generation !== this.lastIOSPlaybackGeneration ||
      snapshot.trackHash !== this.state.queue[this.state.queueIndex]?.contentHash;
    this.lastIOSPlaybackGeneration = snapshot.generation;
    if (!this.foreground && !changed && !snapshot.feedDone && !snapshot.feedError) return;
    const foreground = this.foreground;
    this.setState(previous => {
      if (snapshot.generation < this.lastIOSPlaybackGeneration || this.changingTrack || previous.busy) return null;
      const index = previous.queue.findIndex(track => track.contentHash === snapshot.trackHash);
      if (index < 0) return null; // Never put another source's clock on the selected song.
      const track = previous.queue[index]!;
      const prepared = this.preparedTracks.get(track.contentHash);
      const value = snapshot.status;
      return {
        queueIndex: index, selectedUri: track.uri, fileName: track.name, metadata: track.metadata,
        durationMs: snapshot.durationMs > 0 ? snapshot.durationMs : prepared?.durationMs || track.metadata.durationMs || 0,
        positionMs: value.positionMs ?? 0,
        decodedMs: ((value.decodedSamplePos ?? 0) * 1000) / 48000,
        fifoFrames: value.fifoFrames ?? 0, preparingAudio: value.preparingAudio === true,
        playing: snapshot.hasPlayback && !snapshot.feedDone, ended: snapshot.feedDone,
        paused: value.paused ?? false, error: snapshot.feedError ?? null,
        authoredPlayback:value.authoredPlayback===true,sourceCodec: value.sourceCodec ?? "", alacUpmixActive: value.alacUpmixActive === true,
        outputChannels: value.outputChannels ?? 2, systemSpatial360RAActive: value.systemSpatial360RAActive === true,
        layout: value.outputLayout ?? previous.layout,
        headYaw: previous.headTrackingEnabled && Number.isFinite(value.listenerYawDegrees) ? value.listenerYawDegrees! : previous.headYaw,
        soundingObjectIds: snapshot.feedDone ? [] : foreground ? value.soundingObjectIds : previous.soundingObjectIds,
        objects: snapshot.feedDone || changed && !foreground ? [] : foreground
          ? Object.values(snapshot.objects).filter(object => object.hasPos && object.pos.every(Number.isFinite)) : previous.objects,
        hrtfStatus: snapshot.hrtfStatus, renderingStatus: this.playbackDescription(value, snapshot.feedDone),
      };
    });
  }

  private advancePlaylist() {
    // Both native players own EOF while JS is suspended. Never advance twice.
    if (this.engine?.configurePlaybackQueue && (Platform.OS === "ios" || this.engine.playbackSnapshot)) return;
    const items = this.state.queue.filter(track => !track.preparation).map(track => ({ id: track.contentHash }));
    const currentId = this.state.queue[this.state.queueIndex]?.contentHash ?? null;
    const nextId = nextPlaylistItemId(items, currentId, this.state.playbackMode);
    if (nextId !== null) void this.selectTrack(this.state.queue.findIndex(track => track.contentHash === nextId));
  }

  private togglePause = () => {
    try {
      const engine = this.getEngine();
      const paused = !this.state.paused;
      const applied = paused ? engine.pause() : engine.resume();
      if (applied !== false) this.setState({ paused });
      else this.pollStatus();
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private adjustYaw = (delta: number) => {
    try {
      const headYaw = Math.max(-180, Math.min(180, this.state.headYaw + delta));
      if (this.state.playing && !this.state.ended) this.getEngine().setHeadYaw(headYaw);
      this.setState({ headYaw });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private resetYaw = () => {
    try {
      if (this.state.playing && !this.state.ended) this.getEngine().resetHeadPose();
      this.setState({ headYaw: 0 });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private stop = () => {
    try {
      this.engine?.stop();
      this.setState({ authoredPlayback:false,sourceCodec: "", alacUpmixActive: false, outputChannels: 2, systemSpatial360RAActive: false, playing: false, ended: false, paused: false, positionMs: 0, decodedMs: 0, fifoFrames: 0, objects: [], soundingObjectIds: undefined });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  private setListeningProfile = async (value: ListeningProfile) => {
    if (this.state.busy || this.changingTrack || this.state.authoredPlayback || this.state.systemSpatial360RAActive) throw new Error("当前播放模式不能应用试听设置");
    const profile = listeningProfile(value);
    if (this.artworkPreview) {
      const revision = ++this.listeningProfileRevision;
      this.appliedListeningProfileRevision = revision;
      this.appliedListeningProfile = profile;
      this.setState({ listeningProfile: profile });
      return;
    }
    if (!this.getEngine().setListeningProfile) throw new Error("请更新原生模块以使用试听校准");
    await this.applyListeningProfile(
      () => this.getEngine().setListeningProfile!(JSON.stringify(profile)),
      profile,
    );
  };
  private setDiffuseFieldTuning = async (enabled: boolean) => {
    if (this.state.busy || this.changingTrack || this.state.authoredPlayback || this.state.systemSpatial360RAActive) throw new Error("当前播放模式不能应用试听设置");
    if (this.artworkPreview) { await this.setListeningProfile(withDiffuseFieldTuning(this.state.listeningProfile, enabled)); return; }
    const setter = this.getEngine().setDiffuseFieldTuning;
    if (!setter) { await this.setListeningProfile(withDiffuseFieldTuning(this.state.listeningProfile, enabled)); return; }
    await this.applyListeningProfile(() => setter(enabled));
  };
  private setPerSourceDiffuseField = async (enabled: boolean) => {
    if (this.state.busy || this.changingTrack || this.state.authoredPlayback || this.state.systemSpatial360RAActive) throw new Error("当前播放模式不能应用试听设置");
    if (this.artworkPreview) { await this.setListeningProfile(withPerSourceDiffuseField(this.state.listeningProfile, enabled)); return; }
    const setter = this.getEngine().setPerSourceDiffuseField;
    if (!setter) { await this.setListeningProfile(withPerSourceDiffuseField(this.state.listeningProfile, enabled)); return; }
    await this.applyListeningProfile(() => setter(enabled));
  };

  private setSpatialEnhancement = (spatialEnhancementEnabled: boolean) => {
    if(this.state.authoredPlayback)return false;
    if (this.changingTrack || this.state.busy || this.state.systemSpatial360RAActive) return false;
    try {
      const setter = this.getEngine().setSpatialEnhancement;
      if (!setter) throw new Error("请更新原生模块以启用空间层增强");
      setter(spatialEnhancementEnabled);
      this.setState({ spatialEnhancementEnabled, error: null });
      return true;
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
      return false;
    }
  };

  private setJocSparsePredictorRestart = (jocSparsePredictorRestart: boolean) => {
    if (this.state.busy || this.state.authoredPlayback) return false;
    try {
      if (!this.artworkPreview) {
        const setter = this.getEngine().setJocSparsePredictorRestart;
        if (!setter) throw new Error("请更新原生模块以使用 JOC 稀疏解码对比");
        setter(jocSparsePredictorRestart);
      }
      this.setState({ jocSparsePredictorRestart, error: null });
      return true;
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
      return false;
    }
  };

  private setAppleLoudness = (appleLoudnessEnabled: boolean) => {
    if(this.state.authoredPlayback || !this.state.volumeBalanceEnabled || this.state.busy)return false;
    try {
      if(!this.artworkPreview){
        const setter=this.getEngine().setAppleLoudness;
        if(!setter)throw new Error("请更新原生模块以使用对齐 Apple 响度");
        setter(appleLoudnessEnabled);
      }
      this.setState({appleLoudnessEnabled,error:null});
      return true;
    } catch(error) {
      this.setState({error:error instanceof Error?error.message:String(error)});
      return false;
    }
  };
  private setVolumeBalance = (volumeBalanceEnabled: boolean) => {
    if(this.state.authoredPlayback)return false;
    try {
      if(!this.artworkPreview)this.getEngine().setVolumeBalance(volumeBalanceEnabled);
      this.setState({ volumeBalanceEnabled, error: null });
      return true;
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
      return false;
    }
  };

  private setVolume = (volume: number) => {
    try {
      // Native system sliders already changed the device volume. Mirroring it
      // into DSP gain would attenuate the same audio a second time.
      if (!hasSystemVolumeSlider) this.getEngine().setVolume(volume);
      this.setState({ volume });
    } catch (error) {
      this.setState({ error: error instanceof Error ? error.message : String(error) });
    }
  };

  render() {
    const previewProps = __DEV__ && this.artworkPreview ? {
      previewMode: true,
      seekTo: (positionMs: number) => this.setState(state => ({ positionMs: Math.max(0, Math.min(positionMs, state.durationMs - 1)), ended: false, playing: state.ended ? true : state.playing, paused: state.ended ? false : state.paused })),
      selectTrack: (index: number) => {
        const track = this.state.queue[index];
        if (track) this.setState({ queueIndex: index, selectedUri: track.uri, fileName: track.name, metadata: track.metadata, positionMs: 0 });
      },
      play: () => this.setState({ playing: true, paused: false }),
      togglePause: () => this.setState(state => ({ playing: true, paused: !state.paused })),
      stop: () => this.setState({ playing: false, paused: true, positionMs: 0 }),
      setVolume: (volume: number) => this.setState({ volume }),
      setBinauralEnabled: (binauralEnabled: boolean) => this.setState(previous => ({ binauralEnabled, headTrackingEnabled: binauralEnabled && previous.headTrackingEnabled })),
      setHeadTracking: (headTrackingEnabled: boolean) => this.setState({ headTrackingEnabled }),
      setRendering: (directObjects: boolean, directionalObjects: boolean) => this.setState({ directObjects, directionalObjects }),
    } : {};
    return <RemotePlayer {...this.state} fileOpenLyrics={this.fileOpenLyrics} onLyricPreparationPreferences={this.onLyricPreparationPreferences} attachLyrics={this.attachLyrics} setHeadTracking={this.setHeadTracking} setBinauralEnabled={this.setBinauralEnabled} setSystemSpatial360RA={this.setSystemSpatial360RA} setAlacStereoUpmix={this.setAlacStereoUpmix} setSystemSpatialStereo={this.setSystemSpatialStereo} chooseFile={this.chooseFile} play={this.playSelected}
      selectTrack={this.selectTrack} previous={() => this.skipTrack(-1)} next={() => this.skipTrack(1)} setPlaybackMode={this.setPlaybackMode}
      seekTo={this.seekTo} togglePause={this.togglePause} stop={this.stop} adjustYaw={this.adjustYaw}
      resetYaw={this.resetYaw} setVolume={this.setVolume} setVolumeBalance={this.setVolumeBalance} setAppleLoudness={this.setAppleLoudness} setJocSparsePredictorRestart={this.setJocSparsePredictorRestart} listeningProfile={this.state.listeningProfile} setListeningProfile={this.setListeningProfile} setDiffuseFieldTuning={this.setDiffuseFieldTuning} setPerSourceDiffuseField={this.setPerSourceDiffuseField} setSpatialEnhancement={this.setSpatialEnhancement} setSpatialCueDb={this.setSpatialCueDb} setRenderingPreset={this.setRenderingPreset} setRendering={this.setObjectRendering} setRoom={this.setRoom} setNearField={this.setNearField} {...previewProps} />;
  }
}
