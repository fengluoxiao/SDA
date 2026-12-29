import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { build } from "esbuild";

const categories = ["device", "playback", "sound", "interface", "system"];
const sections = {
  device: ["当前输出设备", "电脑调试耳机配置"],
  playback: ["播放操作", "歌词", "封面", "播放"],
  sound: ["声音增强", "360 Reality Audio", "ALAC 立体声", "空间渲染", "空间线索强度"],
  interface: ["界面布局", "导航栏", "空间视图", "主题色"],
  system: ["应用与输出", "远程诊断"],
};

const settings = readFileSync("apps/mobile/src/AndroidSettings.tsx", "utf8");
const chrome = readFileSync("apps/mobile/src/AndroidChrome.tsx", "utf8");
const kotlin = readFileSync("apps/mobile/modules/sda-core/android/src/main/java/app/sda/mobile/sda/SdaAndroidChromeModule.kt", "utf8");

for (const [index, id] of categories.entries()) {
  const marker = `{category("${id}", <>`;
  const start = settings.indexOf(marker);
  assert.notEqual(start, -1, `missing Android settings category ${id}`);
  const bodyStart = start + marker.length;
  const nextId = categories[index + 1];
  const bodyEnd = nextId ? settings.indexOf(`{category("${nextId}", <>`, bodyStart) : settings.indexOf("</ScrollView>", bodyStart);
  assert.notEqual(bodyEnd, -1, `unterminated Android settings category ${id}`);
  const body = settings.slice(bodyStart, bodyEnd);
  const actualTitles = [...body.matchAll(/section\("([^"]+)"/g)].map(match => match[1]);
  assert.deepEqual(actualTitles, sections[id], `${id} must contain exactly its expected sections`);
}
const allSectionTitles = [...settings.matchAll(/section\("([^"]+)"/g)].map(match => match[1]);
assert.equal(allSectionTitles.length, Object.values(sections).flat().length, "every settings section must belong to exactly one category");
assert.equal(new Set(allSectionTitles).size, allSectionTitles.length, "settings sections must not be duplicated across categories");

for (const callback of [
  "p.play", "p.stop", "p.setVolumeBalance", "p.setAppleLoudness",
  "p.setSpatialEnhancement", "p.setAlacStereoUpmix", "p.setRenderingPreset", "p.setSpatialCueDb",
  "p.setListeningProfile", "navigation.setOnlineLyricsEnabled", "navigation.setMotionArtwork",
  "navigation.setHideMotionArtworkHeader", "navigation.setTabletPortraitLayout", "navigation.setLandscapeSideTabs",
  "navigation.setSideTabPosition", "navigation.setImmersiveSpace", "navigation.setCardboard",
  "navigation.setShowChannelSpeakers", "navigation.setSpace120Fps", "appTheme.setTheme",
  "configureDiagnostics", "headphone.bind", "headphone.importFile", "headphone.exportFile",
  "headphone.remove", "headphoneDebug.configure", "headphoneDebug.approve", "headphoneDebug.copy",
]) {
  assert.ok(settings.includes(callback), `missing preserved settings callback ${callback}`);
}
assert.doesNotMatch(settings, /播放模式|setPlaybackMode/);

assert.match(settings, /display: activeTab === id \? "flex" : "none"/);
assert.match(settings, /paddingBottom: 32 \+ insets\.bottom \+ ANDROID_SETTINGS_TAB_BAR_HEIGHT/);
assert.match(settings, /<AndroidSettingsTabs selected=/);
assert.match(settings, /onSelect=\{selectTab\}/);
assert.match(settings, /scrollRef\.current\?\.scrollTo\(\{ y: 0, animated: false \}\)/);
assert.match(settings, /style=\{\[s\.tabDock, \{ bottom: insets\.bottom \}\]\}/);
assert.match(chrome, /ANDROID_SETTINGS_TAB_BAR_HEIGHT = 74/);
assert.ok(!settings.includes("settings-tabs"), "Android settings must stay independent from the iOS settings-tabs module");

const categoryBranch = kotlin.slice(
  kotlin.indexOf('if (presentation == "category-tabs")'),
  kotlin.indexOf('if (presentation == "rail")'),
);
assert.match(kotlin, /"category-tabs"/);
assert.match(kotlin, /Prop\("tabItems"\)/);
assert.match(kotlin, /value\.coerceIn\(0, 4\)/);
assert.match(kotlin, /private val safeSelected get\(\) = selected\.coerceIn\(0, if \(presentation == "category-tabs"\) 4 else 2\)/);
assert.match(categoryBranch, /parseChromeTabItems\(tabItems\)/);
assert.match(categoryBranch, /padding\(top = 8\.dp, bottom = 10\.dp\)/);
assert.match(categoryBranch, /LiquidBottomTabs\(selectedTabIndex = selection/);
assert.match(categoryBranch, /tabsCount = items\.size/);
assert.match(categoryBranch, /height = 56\.dp/);
assert.match(categoryBranch, /items\.forEachIndexed/);

const result = await build({
  entryPoints: ["apps/mobile/src/AndroidChrome.tsx"],
  bundle: true,
  platform: "node",
  format: "cjs",
  write: false,
  jsx: "transform",
  jsxFactory: "React.createElement",
  jsxFragment: "React.Fragment",
  external: [
    "react",
    "react-native",
    "expo",
    "react-native-safe-area-context",
    "./RemotePlayer",
    "./android-material-theme",
    "./app-theme",
    "./android-chrome-model",
    "./AndroidSymbol",
  ],
});

const palette = {
  bg: "#fdfcff", panel: "#eeedf1", ink: "#1a1c1e", muted: "#43474e", line: "#c3c6cf",
  primary: "#1e5fa6", container: "#d4e3ff", onContainer: "#001c3a", onPrimary: "#ffffff", error: "#ba1a1a",
};
const react = {
  Fragment: "Fragment",
  createElement: (type, props, ...children) => ({ type, props: { ...props, children: children.flat(Infinity) } }),
};

function loadAndroidChrome(native) {
  const module = { exports: {} };
  const previousExpo = globalThis.expo;
  globalThis.expo = native ? { modules: { SdaAndroidChrome: {} } } : {};
  const mockRequire = name => {
    if (name === "react") return react;
    if (name === "react-native") return {
      Platform: { OS: "android" },
      Pressable: "Pressable",
      Text: "Text",
      View: "View",
      StyleSheet: { create: value => value, hairlineWidth: 1, absoluteFill: {} },
    };
    if (name === "expo") return { requireNativeView: () => "SdaAndroidChrome" };
    if (name === "react-native-safe-area-context") return { useSafeAreaInsets: () => ({ top: 24 }) };
    if (name === "./app-theme") return { useAppTheme: () => ({ id: "sakiko", accent: "#7799CC" }) };
    if (name === "./android-material-theme") return { androidMaterialTheme: () => palette };
    if (name === "./android-chrome-model") return {
      ANDROID_BOTTOM_TAB_WIDTH: 264,
      androidChromeState: player => ({ hasTrack: !!player.selectedUri, showMini: false, playing: false, height: 74 }),
      androidHeaderLayout: () => ({ top: 24, height: 80, contentTop: 88 }),
      isAndroidTabIndex: index => Number.isInteger(index) && index >= 0 && index < 3,
    };
    if (name === "./AndroidSymbol") return { AndroidSymbol: "AndroidSymbol" };
    throw new Error(`Unexpected Android settings tab test dependency: ${name}`);
  };
  try {
    new Function("require", "module", "exports", "__DEV__", result.outputFiles[0].text)(
      mockRequire, module, module.exports, false,
    );
  } finally {
    globalThis.expo = previousExpo;
  }
  return module.exports;
}

const expectedTabs = [
  { id: "device", label: "设备", symbol: "speaker.fill" },
  { id: "playback", label: "播放", symbol: "play.fill" },
  { id: "sound", label: "声音", symbol: "speaker.wave.2.fill" },
  { id: "interface", label: "界面", symbol: "list.bullet" },
  { id: "system", label: "系统", symbol: "gearshape" },
];

const nativeApi = loadAndroidChrome(true);
assert.equal(nativeApi.hasAndroidChrome, true);
const nativeSelections = [];
const nativeTabs = nativeApi.AndroidSettingsTabs({
  selected: 1, onSelect: index => nativeSelections.push(index), dark: false, accent: palette.primary, backgroundColor: palette.bg,
});
assert.equal(nativeTabs.type, "SdaAndroidChrome");
assert.equal(nativeTabs.props.presentation, "category-tabs");
assert.equal(nativeTabs.props.selected, 1);
assert.equal(nativeTabs.props.dark, false);
assert.equal(nativeTabs.props.accentColorValue, palette.primary);
assert.equal(nativeTabs.props.backgroundColorValue, palette.bg);
assert.equal(nativeTabs.props.style.height, 74);
assert.equal(nativeTabs.props.style.maxWidth, 264);
assert.deepEqual(JSON.parse(nativeTabs.props.tabItems), expectedTabs);
nativeTabs.props.onSelect({ nativeEvent: { index: 3 } });
nativeTabs.props.onSelect({ nativeEvent: { index: 1 } });
nativeTabs.props.onSelect({ nativeEvent: { index: -1 } });
nativeTabs.props.onSelect({ nativeEvent: { index: 5 } });
nativeTabs.props.onSelect({ nativeEvent: { index: 2.5 } });
assert.deepEqual(nativeSelections, [3], "native tabs accept only valid inactive indexes");
assert.equal(nativeApi.AndroidSettingsTabs({
  selected: 99, onSelect() {}, dark: true, accent: palette.primary, backgroundColor: palette.bg,
}).props.selected, 4, "native selection clamps to the five available categories");

const fallbackApi = loadAndroidChrome(false);
assert.equal(fallbackApi.hasAndroidChrome, false);
const fallbackSelections = [];
const fallbackTabs = fallbackApi.AndroidSettingsTabs({
  selected: 1, onSelect: index => fallbackSelections.push(index), dark: false, accent: palette.primary, backgroundColor: palette.bg,
});
assert.equal(fallbackTabs.type, "View");
assert.equal(fallbackTabs.props.style.height, 74);
assert.equal(fallbackTabs.props.style.maxWidth, 264);
assert.equal(fallbackTabs.props.style.paddingTop, 8);
assert.equal(fallbackTabs.props.style.paddingBottom, 10);
const fallbackBar = Array.isArray(fallbackTabs.props.children) ? fallbackTabs.props.children[0] : fallbackTabs.props.children;
const fallbackItems = fallbackBar.props.children;
assert.equal(fallbackItems.length, 5);
assert.deepEqual(fallbackItems.map(item => item.props.accessibilityLabel), expectedTabs.map(tab => tab.label));
assert.deepEqual(fallbackItems.map(item => item.props.accessibilityState.selected), [false, true, false, false, false]);
fallbackItems[3].props.onPress();
fallbackItems[1].props.onPress();
assert.deepEqual(fallbackSelections, [3], "fallback tabs accept only valid inactive indexes");

console.log("Android settings bottom tabs: five mapped categories, native LiquidBottomTabs bridge, fallback selection and preserved callbacks passed.");
