export const IOS_SETTINGS_TABS = [
  { id: "device", label: "设备", symbol: "headphones" },
  { id: "playback", label: "播放", symbol: "play.circle" },
  { id: "sound", label: "声音", symbol: "waveform" },
  { id: "interface", label: "界面", symbol: "rectangle.3.group" },
  { id: "system", label: "系统", symbol: "gearshape" },
] as const;

export type IOSSettingsTabId = (typeof IOS_SETTINGS_TABS)[number]["id"];
