/** Preload: expose the minimal file-access bridge to the web build. */
const { contextBridge, ipcRenderer, webUtils } = require("electron");
let authoredRoomEditor=null;
let nativeBackdrop = process.argv.find(arg => arg.startsWith("--sda-native-backdrop="))?.split("=")[1] === "acrylic" ? "acrylic" : "none";
ipcRenderer.on("sda:window-backdrop", (_event, material) => {
  nativeBackdrop = material === "acrylic" ? "acrylic" : "none";
  if (document.documentElement) document.documentElement.dataset.nativeBackdrop = nativeBackdrop;
});

// Mark the platform on <html> so CSS can adapt (e.g. macOS traffic lights).
// In Electron's preload the document exists but may be a blank shell;
// guard against a null root and also run on DOMContentLoaded as fallback.
try { if (document.documentElement) document.documentElement.dataset.platform = process.platform; } catch {}
document.addEventListener("DOMContentLoaded", () => {
  document.documentElement.dataset.platform = process.platform;
  document.documentElement.dataset.nativeBackdrop = nativeBackdrop;
  if (process.platform === "win32") {
    const syncTheme = () => ipcRenderer.send("sda:window-theme", document.documentElement.dataset.theme === "light" ? "light" : "dark");
    syncTheme();
    new MutationObserver(syncTheme).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  }
  try {
    const { ipcRenderer } = require("electron");
    ipcRenderer.on("sda:window-state", (_event, state) => {
      if (document.documentElement) document.documentElement.dataset.fullscreen = (typeof state === "object" ? !!state.fullscreen : false) ? "true" : "false";
    });
  } catch {}
});

const rendererModeArg = process.argv.find((arg) => arg.startsWith("--sda-electron-renderer="));
const rendererMode = rendererModeArg?.split("=", 2)[1] ?? "swiftshader";
const electron3D = rendererMode !== "2d";

const pendingOpenPaths = [];
let openFileCallback = null;
ipcRenderer.on("sda:open-file", (_event, filePath) => {
  if (openFileCallback) openFileCallback(filePath);
  else pendingOpenPaths.push(filePath);
});

function subscribe(channel, callback) {
  const listener = (_event, value) => callback(value);
  ipcRenderer.on(channel, listener);
  return () => ipcRenderer.removeListener(channel, listener);
}

contextBridge.exposeInMainWorld("sdaDesktop", {
  performancePlayback: value => ipcRenderer.send("sda:performance-playback",{...value,observedAt:Date.now()}),
  performanceEndpoint: () => ipcRenderer.invoke("sda:performance-endpoint"),
  getRemotePairingKey: () => ipcRenderer.invoke("sda:remote-pairing-key"),
  getRemoteStatus: () => ipcRenderer.invoke("sda:remote-status"),
  remoteSession: (action, value) => ipcRenderer.invoke("sda:remote-session", action, value),
  nativeRendererEnd:(sample)=>ipcRenderer.invoke('sda:native-renderer-end',sample),
  remoteCommand: command => ipcRenderer.invoke("sda:remote-command", command),
  publishRemoteScene: scene => ipcRenderer.send("sda:remote-scene", scene),
  publishRemoteState: state => ipcRenderer.send("sda:remote-state", state),
  completeRemoteControl: (id, error) => ipcRenderer.send("sda:remote-complete", id, error),
  onRemoteStatus: callback => subscribe("sda:remote-status", callback),
  onRemoteControl: callback => subscribe("sda:remote-control", callback),
  onRemoteSuspend: callback => subscribe("sda:remote-suspend", callback),
  onRemoteResult: callback => subscribe("sda:remote-result", callback),
  electron3D,
  browseMedia: (action, value) => ipcRenderer.invoke("sda:media-browser", action, value),
  browsePersonalHrtf: (action, value) => ipcRenderer.invoke("sda:personal-hrtf-browser", action, value),
  listPersonalHrtf: () => ipcRenderer.invoke("sda:list-personal-hrtf"),
  renamePersonalHrtf: (id,name) => ipcRenderer.invoke("sda:rename-personal-hrtf",id,name),
  personalHrtfArchive: (action,id,value) => ipcRenderer.invoke("sda:personal-hrtf-archive",action,id,value),
  generatePersonalHrtf: (parameters, assessment) => ipcRenderer.invoke("sda:generate-personal-hrtf", parameters, assessment),
  recommendPersonalHrtf: (assessment) => ipcRenderer.invoke("sda:recommend-personal-hrtf", assessment),
  importPersonalHrtf: (sourcePath) => ipcRenderer.invoke("sda:import-personal-hrtf", sourcePath),
  windowControl: action => ipcRenderer.invoke("sda:window-control", action),
  getWindowMaximized: () => ipcRenderer.invoke("sda:window-state"),
  onWindowMaximized: callback => subscribe("sda:window-state", (state) => callback(typeof state === "object" ? state.maximized : state)),
  onWindowFullscreen: callback => subscribe("sda:window-state", (state) => callback(typeof state === "object" ? !!state.fullscreen : false)),
  rendererMode,
  getOutputLatencySeconds: () => ipcRenderer.sendSync("sda:get-output-latency-seconds"),
  setOutputLatencySeconds: (seconds) => ipcRenderer.sendSync("sda:set-output-latency-seconds", seconds),
  getVolumeBalanceEnabled: () => ipcRenderer.sendSync("sda:get-volume-balance-enabled"),
  setVolumeBalanceEnabled: (enabled) => ipcRenderer.sendSync("sda:set-volume-balance-enabled", enabled),
  getHeadTrackingStatus: () => ipcRenderer.invoke("sda:head-tracking-status"),
  getHeadTrackingHelper: () => ipcRenderer.invoke("sda:head-tracking-helper"),
  selectHeadTrackingHelper: () => ipcRenderer.invoke("sda:head-tracking-select-helper"),
  useBundledHeadTrackingHelper: () => ipcRenderer.invoke("sda:head-tracking-use-bundled-helper"),
  startHeadTracking: () => ipcRenderer.invoke("sda:head-tracking-start"),
  stopHeadTracking: () => ipcRenderer.invoke("sda:head-tracking-stop"),
  recenterHeadTracking: () => ipcRenderer.invoke("sda:head-tracking-recenter"),
  getNativeRendererStatus: () => ipcRenderer.invoke("sda:native-renderer-status"),
  openAsioControlPanel: () => ipcRenderer.invoke("sda:open-asio-control-panel"),
  takeoverAirpodsAudio: () => ipcRenderer.invoke("sda:takeover-airpods-audio"),
  getOutputDevices: () => ipcRenderer.invoke("sda:output-devices"),
  setOutputDevice: value => ipcRenderer.invoke("sda:set-output-device", value),
  onRoomLayoutApplied: callback => subscribe("sda:room-layout-applied", callback),
  onOutputDevices: callback => subscribe("sda:output-devices", callback),
  startNativeRenderer: () => ipcRenderer.invoke("sda:native-renderer-start"),
  stopNativeRenderer: () => ipcRenderer.invoke("sda:native-renderer-stop"),
  getNativeRendererHealth: () => ipcRenderer.invoke("sda:native-renderer-health"),
  nativeFileProbe: path => ipcRenderer.invoke("sda:native-file-command", { action: "probe", session: `probe:${Date.now()}`, path }),
  nativeFileCommand: command => ipcRenderer.invoke("sda:native-file-command", command),
  onNativeFileState: callback => { const listener = (_event, data) => callback(data); ipcRenderer.on("sda:native-file-state", listener); return () => ipcRenderer.removeListener("sda:native-file-state", listener); },
  nativeRendererSource: (source) => ipcRenderer.invoke("sda:native-renderer-source", source),
  nativeRendererRemoveSource: (id, atSample) => ipcRenderer.invoke("sda:native-renderer-remove-source", id, atSample),
  nativeRendererEvents: (events) => ipcRenderer.invoke("sda:native-renderer-events", events),
  nativeRendererReset: (origin) => ipcRenderer.invoke("sda:native-renderer-reset", origin),
  nativeRendererMuted: (id, muted, atSample) => ipcRenderer.invoke("sda:native-renderer-muted", id, muted, atSample),
  nativeRendererLfeMuted: (muted) => ipcRenderer.invoke("sda:native-renderer-lfe-muted", muted),
  nativeRendererSpeakerMutes: (names, focus) => ipcRenderer.invoke("sda:native-renderer-speaker-mutes", names, focus),
  nativeRendererVolume: (volume) => ipcRenderer.invoke("sda:native-renderer-volume", volume),
  nativeRendererAppleLoudness: (enabled) => ipcRenderer.invoke("sda:native-renderer-apple-loudness", enabled),
  nativeRendererProgramEnabled: (enabled) => ipcRenderer.invoke("sda:native-renderer-program-enabled", enabled),
  nativeRendererDownmixTrims: (updates) => ipcRenderer.invoke("sda:native-renderer-downmix-trims", updates),
  nativeRendererProgramGain: (gain, atSample) => ipcRenderer.invoke("sda:native-renderer-program-gain", gain, atSample),
  nativeRendererBinauralEq: (bands, lowCut) => ipcRenderer.invoke("sda:native-renderer-binaural-eq", bands, lowCut),
  nativeRendererHeadphoneProfile: (id, source) => ipcRenderer.invoke("sda:native-renderer-headphone-profile", id, source),
  nativeRendererPose: (orientation) => ipcRenderer.invoke("sda:native-renderer-pose", orientation),
  nativeRendererClearPose: () => ipcRenderer.invoke("sda:native-renderer-clear-pose"),
  nativeRendererHrtf: (set, wetWeight) => ipcRenderer.invoke("sda:native-renderer-hrtf", set, wetWeight),
  nativeRendererStereoMode: (mode) => ipcRenderer.invoke("sda:native-renderer-stereo-mode", mode),
  probeAuthoredFile: filePath => ipcRenderer.invoke("sda:probe-authored-file",filePath),
  openAuthoredFile: (filePath,layout) => ipcRenderer.invoke("sda:open-authored-file",filePath,layout),
  pullAuthoredFile: id => ipcRenderer.invoke("sda:pull-authored-file",id,4096),
  closeAuthoredFile: id => ipcRenderer.invoke("sda:close-authored-file",id),
  bindAuthoredRoomEditor: callback=>{authoredRoomEditor=callback;return ()=>{if(authoredRoomEditor===callback)authoredRoomEditor=null;}},
  setAuthoredFileCinema:(id,settings,profileId)=>ipcRenderer.invoke("sda:authored-cinema",id,settings,profileId),
  setAuthoredFileLayout: (id,layout) => ipcRenderer.invoke("sda:layout-authored-file",id,layout),
  analyzeStereoLoudness: filePath => ipcRenderer.invoke("sda:stereo-loudness", filePath),
  cancelStereoLoudness: () => ipcRenderer.invoke("sda:stereo-loudness-cancel"),
  onStereoLoudnessProgress: callback => subscribe("sda:stereo-loudness-progress", callback),
  getCinemaSettings: () => ipcRenderer.invoke("sda:cinema-settings"),
  listCinemaRooms: () => ipcRenderer.invoke("sda:cinema-rooms"),
  importCinemaRoom: () => ipcRenderer.invoke("sda:cinema-import"),
  deleteCinemaRoom: (id) => ipcRenderer.invoke("sda:cinema-delete", id),
  exportCinemaReport: (id) => ipcRenderer.invoke("sda:cinema-export-report", id),
  nativeRendererCinema: async (settings,profileId)=>{const mode=await ipcRenderer.invoke("sda:authored-room-mode");if(mode){if(mode!=="wav-master")throw Error("只有 WAV 母版允许调整房间；SDAR / M4A 为交付文件");if(!authoredRoomEditor)throw Error("请等待母版载入完成");return authoredRoomEditor(settings,profileId);}return ipcRenderer.invoke("sda:native-renderer-cinema",settings,profileId);},
  roomLabStatus: () => ipcRenderer.invoke("sda:room-lab-status"),
  roomLabGenerate: (config) => ipcRenderer.invoke("sda:room-lab-generate", config),
  roomLabCancel: () => ipcRenderer.invoke("sda:room-lab-cancel"),
  nativeRendererComparisonGain: (gainDb) => ipcRenderer.invoke("sda:comparison-gain",gainDb),
  getListeningProfile: () => ipcRenderer.sendSync("sda:get-listening-profile"),
  setListeningProfile: (settings) => ipcRenderer.invoke("sda:set-listening-profile", settings),
  getSpatialBalanceEnabled: () => ipcRenderer.sendSync("sda:get-spatial-balance-enabled"),
  nativeRendererSpatialBalance: (enabled) => ipcRenderer.invoke("sda:native-renderer-spatial-balance", enabled),
  nativeRendererObjectRendering: (enabled) => ipcRenderer.invoke("sda:native-renderer-object-rendering", enabled),
  nativeRendererBinauralEnabled: (enabled) => ipcRenderer.invoke("sda:native-renderer-binaural-enabled", enabled),
  nativeRendererObjectHrtf: (enabled) => ipcRenderer.invoke("sda:native-renderer-object-hrtf", enabled),
  nativeRendererDirectionalHrtf: (enabled) => ipcRenderer.invoke("sda:native-renderer-directional-hrtf", enabled),
  nativeRendererProgramCodec: (codec) => ipcRenderer.invoke("sda:native-renderer-program-codec", codec),
  nativeRendererNearField: (settings) => ipcRenderer.invoke("sda:native-renderer-near-field", settings),
  nativeRendererSourceExtent: (settings) => ipcRenderer.invoke("sda:native-renderer-source-extent", settings),
  nativeRendererLayout: (layout) => ipcRenderer.invoke("sda:native-renderer-layout", layout),
  nativeRendererOutputActive: (active) => ipcRenderer.invoke("sda:native-renderer-output-active", active),
  nativeRendererStartAt: (origin) => ipcRenderer.invoke("sda:native-renderer-start-at", origin),
  nativeRendererPause: (paused) => ipcRenderer.invoke("sda:native-renderer-pause", paused),
  nativeRendererFrame: (samplePos, entries, events) => ipcRenderer.invoke("sda:native-renderer-frame", samplePos, entries, events),
  onNativeRendererStatus: (callback) => subscribe("sda:native-renderer-status", callback),
  onNativeRendererObjectActivity: (callback) => subscribe("sda:native-renderer-object-activity", callback),
  onHeadTrackingStatus: (callback) => subscribe("sda:head-tracking-status", callback),
  onHeadTrackingPose: (callback) => subscribe("sda:head-tracking-pose", callback),
  onHeadTrackingRecenter: (callback) => subscribe("sda:head-tracking-recenter", callback),
  localFilePath: (file) => webUtils.getPathForFile(file),
  upmixExportBalancesVersion: 1,
  exportUpmixWav: (inputPath, options) => ipcRenderer.invoke("sda:upmix-export-start", inputPath, options),
  getExportCapabilities: () => ipcRenderer.invoke("sda:upmix-export-capabilities"),
  getUpmixExportStatus: () => ipcRenderer.invoke("sda:upmix-export-status"),
  cancelUpmixExport: () => ipcRenderer.invoke("sda:upmix-export-cancel"),
  revealUpmixExport: () => ipcRenderer.invoke("sda:upmix-export-reveal"),
  onUpmixExportStatus: callback => subscribe("sda:upmix-export-status", callback),
  pickFile: () => ipcRenderer.invoke("sda:pick-file"),
  pickFolder: () => ipcRenderer.invoke("sda:pick-folder"),
  openPath: (filePath) => ipcRenderer.invoke("sda:open-path", filePath),
  readSlice: (id, offset, length) => ipcRenderer.invoke("sda:read-slice", id, offset, length),
  close: (id) => ipcRenderer.invoke("sda:close", id),
  readBundledHeadphoneFir: (assetPath) => ipcRenderer.invoke("sda:read-bundled-headphone-fir", assetPath),
  readBundledHrtf: (assetPath) => ipcRenderer.invoke("sda:read-bundled-hrtf", assetPath),
  headphoneEditor: (request) => ipcRenderer.invoke("sda:headphone-editor", request),
  importHeadphoneProfile: () => ipcRenderer.invoke("sda:import-headphone-profile"),
  listHeadphoneProfiles: () => ipcRenderer.invoke("sda:list-headphone-profiles"),
  readHeadphoneProfile: (id) => ipcRenderer.invoke("sda:read-headphone-profile", id),
  deleteHeadphoneProfile: (id) => ipcRenderer.invoke("sda:delete-headphone-profile", id),
  onOpenFile: (callback) => {
    openFileCallback = callback;
    for (const filePath of pendingOpenPaths.splice(0)) callback(filePath);
    return () => {
      if (openFileCallback === callback) openFileCallback = null;
    };
  },
});

ipcRenderer.on('sda:performance-notice',(_event,text)=>{
  const show=()=>{const el=document.createElement('div');el.textContent=String(text);el.setAttribute('role','status');Object.assign(el.style,{position:'fixed',top:'48px',left:'50%',transform:'translateX(-50%)',maxWidth:'80vw',padding:'12px 20px',borderRadius:'18px',background:'rgba(35,40,37,.94)',color:'#fff',backdropFilter:'blur(20px)',boxShadow:'0 8px 30px #0004',zIndex:'2147483647',pointerEvents:'none',font:'14px system-ui'});document.body.append(el);setTimeout(()=>el.remove(),8000);};
  if(document.body)show();else document.addEventListener('DOMContentLoaded',show,{once:true});
});
